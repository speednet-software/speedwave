use super::session::{Resume, SessionRequest};
use super::OpenError;
use crate::config::{self, LlmProviderKind};
use crate::defaults::{DEFAULT_FLAGS, DEFAULT_MODEL_ALIAS, EFFORT_LEVELS};
use crate::harness::claude_code;
use crate::llm_selection::LaunchSelection;
use speedwave_claude_code_adapter::CONTAINER_PROJECT_DIR;
use speedwave_harness_protocol::{CoreMessage, ResumeSnapshot};

const MAX_MESSAGE_ID_LEN: usize = 128;

const COMPOSE_MODEL_ENV: &str = "ANTHROPIC_MODEL";

const CLAUDE_CODE_SLUG: &str = "claude-code";

pub(super) struct Provider {
    pub(super) kind: LlmProviderKind,
    pub(super) entry_id: String,
    pub(super) entry_model: Option<String>,
}

pub(super) struct LaunchInputs {
    flags: Vec<String>,
    provider: Provider,
    model_pin: Option<String>,
    model_picker: Option<serde_json::Value>,
    effort_pin: Option<String>,
    rendered_model: Option<String>,
}

pub(super) struct Plan {
    pub(super) start: CoreMessage,
    pub(super) provider: Provider,
    pub(super) spawn_impose: Option<String>,
}

pub(super) fn read_inputs(project: &str) -> Result<LaunchInputs, OpenError> {
    let refused = |e: &dyn std::fmt::Display| OpenError::Refused(e.to_string());
    let data_dir = crate::consts::data_dir();
    let effort_pin = crate::settings::load(project)
        .map_err(|e| refused(&e))?
        .settings
        .effort_pin;
    let resolved = config::resolve_claude_config(project).map_err(|e| refused(&e))?;
    let provider = match resolved.llm.active_provider() {
        Some(entry) => Provider {
            kind: entry.kind,
            entry_id: entry.id.clone(),
            entry_model: entry.model.clone(),
        },
        None => Provider {
            kind: LlmProviderKind::AnthropicOauth,
            entry_id: config::ANTHROPIC_PROVIDER_ID.to_string(),
            entry_model: None,
        },
    };
    let rendered_model = if provider.kind.is_anthropic() {
        None
    } else {
        crate::compose::rendered_service_env_in(
            data_dir,
            project,
            crate::consts::CLAUDE_COMPOSE_SERVICE,
            COMPOSE_MODEL_ENV,
        )
    };
    Ok(LaunchInputs {
        flags: resolved.flags,
        provider,
        model_pin: crate::claude_settings::get_model_pin(data_dir, project),
        model_picker: crate::claude_settings::get_model_picker(data_dir, project),
        effort_pin,
        rendered_model,
    })
}

pub(super) fn assemble(request: &SessionRequest, inputs: LaunchInputs) -> Result<Plan, OpenError> {
    let refused = |e: String| OpenError::Refused(e);
    if let Some(resume) = &request.resume {
        validate_session_id(&resume.session_id).map_err(refused)?;
        if let Some(message) = &resume.at_message {
            validate_message_id(message).map_err(refused)?;
        }
    }
    if let Some(selection) = &request.selection {
        check_selection(selection, &inputs.provider).map_err(refused)?;
    }
    let model_override = request.model_override.as_deref().or(request
        .selection
        .as_ref()
        .and_then(|selection| selection.model.as_deref()));
    let is_anthropic = inputs.provider.kind.is_anthropic();
    let model = if is_anthropic {
        Some(launch_model_id(inputs.model_pin.as_deref(), model_override).map_err(refused)?)
    } else {
        if let Some(model) = model_override {
            log::info!(
                "ignoring the tab model override {model}: the active provider is not Anthropic"
            );
        }
        None
    };
    let launch_settings = is_anthropic
        .then(|| claude_code().picker_settings(inputs.model_picker.as_ref()))
        .flatten();
    let spawn_impose = inputs.rendered_model.as_deref().and_then(|rendered| {
        soft_impose_target(
            inputs.provider.kind,
            &inputs.provider.entry_id,
            inputs.provider.entry_model.as_deref(),
            rendered,
        )
    });
    let (resume_session_id, resume_at_message) = match &request.resume {
        Some(Resume {
            session_id,
            at_message,
        }) => (Some(session_id.clone()), at_message.clone()),
        None => (None, None),
    };
    let resume_snapshot: Option<Box<ResumeSnapshot>> = request
        .resume
        .as_ref()
        .and(request.resume_snapshot.clone().map(Box::new));
    let start = CoreMessage::StartSession {
        model,
        effort: launch_effort_level(inputs.effort_pin.as_deref()),
        resume_session_id,
        resume_at_message,
        working_dir: CONTAINER_PROJECT_DIR.to_string(),
        launch_args: without_default_flags(inputs.flags)
            .into_iter()
            .chain(request.launch_args.iter().cloned())
            .collect(),
        launch_settings,
        resume_snapshot,
    };
    Ok(Plan {
        start,
        provider: inputs.provider,
        spawn_impose,
    })
}

fn check_selection(selection: &LaunchSelection, provider: &Provider) -> Result<(), String> {
    if selection.harness != CLAUDE_CODE_SLUG {
        return Err(format!(
            "the harness '{}' cannot start sessions yet",
            selection.harness
        ));
    }
    if selection.configuration_id != provider.entry_id {
        return Err(format!(
            "the configuration '{}' is not the one applied to the project; apply the change first",
            selection.configuration_id
        ));
    }
    Ok(())
}

fn without_default_flags(flags: Vec<String>) -> Vec<String> {
    let defaults = DEFAULT_FLAGS.len();
    let has_defaults = flags.len() >= defaults
        && flags
            .iter()
            .zip(DEFAULT_FLAGS)
            .all(|(flag, default)| flag == default);
    if has_defaults {
        flags.into_iter().skip(defaults).collect()
    } else {
        flags
    }
}

pub(super) fn soft_impose_target(
    kind: LlmProviderKind,
    entry_id: &str,
    entry_model: Option<&str>,
    observed_model: &str,
) -> Option<String> {
    if kind.is_anthropic() {
        None
    } else {
        let model = entry_model?;
        let expected = crate::model_id::wire_model_id(kind, entry_id, model);
        let observed = crate::model_id::normalize_observed(observed_model, entry_id);
        let matches = observed == crate::model_id::normalize_observed(&expected, entry_id);
        (!matches).then_some(expected)
    }
}

fn launch_effort_level(effort_pin: Option<&str>) -> Option<String> {
    effort_pin
        .filter(|l| EFFORT_LEVELS.contains(l))
        .map(str::to_string)
}

fn launch_model_id(pin: Option<&str>, model_override: Option<&str>) -> Result<String, String> {
    let harness = claude_code();
    match model_override {
        Some(model) => harness.validate_model(model).map(|()| model.to_string()),
        None => Ok(pin
            .filter(|m| harness.validate_model(m).is_ok())
            .map(str::to_string)
            .unwrap_or_else(|| DEFAULT_MODEL_ALIAS.to_string())),
    }
}

/// Accepts a session id of the harness.
pub fn validate_session_id(id: &str) -> Result<(), String> {
    claude_code().validate_session_id(id)
}

/// Accepts the id of a message to resume from.
pub fn validate_message_id(uuid: &str) -> Result<(), String> {
    if uuid.is_empty() {
        return Err("retry uuid must not be empty".to_string());
    }
    if uuid.len() > MAX_MESSAGE_ID_LEN {
        return Err(format!(
            "retry uuid too long (max {MAX_MESSAGE_ID_LEN} chars)"
        ));
    }
    match uuid
        .chars()
        .find(|ch| !(ch.is_ascii_alphanumeric() || *ch == '_' || *ch == '-'))
    {
        Some(ch) => Err(format!("retry uuid contains invalid character: {ch:?}")),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests;

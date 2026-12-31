use super::session::{Resume, SessionRequest};
use super::OpenError;
use crate::compose::SessionEnv;
use crate::config::{self, LlmConfig, LlmProviderKind};
use crate::defaults::{DEFAULT_FLAGS, DEFAULT_MODEL_ALIAS, EFFORT_LEVELS};
use crate::harness::claude_code;
use speedwave_claude_code_adapter::CONTAINER_PROJECT_DIR;
use speedwave_harness_protocol::{CoreMessage, ResumeSnapshot};
use speedwave_llm_config::{DefaultPair, PinnedDefault};

const MAX_MESSAGE_ID_LEN: usize = 128;

const COMPOSE_MODEL_ENV: &str = "ANTHROPIC_MODEL";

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
    session_env: Option<SessionEnv>,
    pinned: Option<PinnedDefault>,
}

pub(super) struct Plan {
    pub(super) start: CoreMessage,
    pub(super) provider: Provider,
    pub(super) spawn_impose: Option<String>,
    pub(super) session_env: Option<SessionEnv>,
    pub(super) pinned: Option<PinnedDefault>,
}

struct Served {
    provider: Provider,
    flags: Vec<String>,
    session_env: Option<SessionEnv>,
}

pub(super) fn read_inputs(request: &SessionRequest) -> Result<LaunchInputs, OpenError> {
    let refused = |e: &dyn std::fmt::Display| OpenError::Refused(e.to_string());
    let project = request.project.as_str();
    let data_dir = crate::consts::data_dir();
    let effective = crate::settings::load(project).map_err(|e| refused(&e))?;
    let pinned = effective.pinned_default();
    let effort_pin = effective.settings.effort_pin;
    let resolved = config::resolve_claude_config(project).map_err(|e| refused(&e))?;
    let served = served_by(
        &resolved.llm,
        resolved.flags,
        request.selection.as_ref(),
        pinned.as_ref(),
    )
    .map_err(|e| refused(&e))?;
    let rendered_model = if served.session_env.is_some() || served.provider.kind.is_anthropic() {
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
        flags: served.flags,
        provider: served.provider,
        model_pin: crate::claude_settings::get_model_pin(data_dir, project),
        model_picker: crate::claude_settings::get_model_picker(data_dir, project),
        effort_pin,
        rendered_model,
        session_env: served.session_env,
        pinned,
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
    let model_override = request.model_override.as_deref().or(request
        .selection
        .as_ref()
        .and_then(|selection| selection.model.as_deref()));
    let is_anthropic = inputs.provider.kind.is_anthropic();
    let model = if is_anthropic {
        let model = launch_model_id(inputs.model_pin.as_deref(), model_override)
            .and_then(|model| permitted(inputs.pinned.as_ref(), model))
            .map_err(refused)?;
        Some(model)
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
        session_env: inputs.session_env,
        pinned: inputs.pinned,
    })
}

fn served_by(
    applied: &LlmConfig,
    project_flags: Vec<String>,
    selection: Option<&DefaultPair>,
    pinned: Option<&PinnedDefault>,
) -> Result<Served, String> {
    if let Some(departure) = selection
        .zip(pinned)
        .and_then(|(selection, pin)| pin.departure_of(selection))
    {
        return Err(departure.to_string());
    }
    let claude_code = claude_code().manifest().slug.as_str();
    if let Some(other) = selection.filter(|selection| selection.harness != claude_code) {
        return Err(crate::harness::cannot_start_sessions(&other.harness));
    }
    let switch = selection
        .map(|selection| {
            crate::compose::session_switch(
                applied,
                &selection.configuration_id,
                selection.model.as_deref(),
            )
        })
        .transpose()
        .map_err(|refusal| refusal.to_string())?
        .flatten();
    Ok(match switch {
        Some(switch) => Served {
            provider: Provider {
                kind: switch.entry.kind,
                entry_id: switch.entry.id,
                entry_model: switch.entry.model,
            },
            flags: switch.flags,
            session_env: Some(switch.env),
        },
        None => Served {
            provider: applied_provider(applied),
            flags: project_flags,
            session_env: None,
        },
    })
}

fn applied_provider(applied: &LlmConfig) -> Provider {
    match applied.active_provider() {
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
    }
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

fn permitted(pinned: Option<&PinnedDefault>, model: String) -> Result<String, String> {
    match pinned.and_then(|pin| pin.model_departure(Some(&model))) {
        Some(departure) => Err(departure.to_string()),
        None => Ok(model),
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

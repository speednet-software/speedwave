use super::session::{Resume, SessionRequest};
use super::OpenError;
use crate::config::{self, LlmProviderKind};
use crate::defaults::{
    CLAUDE_CODE_MODEL_ALIASES, DEFAULT_FLAGS, DEFAULT_MODEL_ALIAS, EFFORT_LEVELS,
    ONE_MILLION_SUFFIX,
};
use speedwave_claude_code_adapter::CONTAINER_PROJECT_DIR;
use speedwave_harness_protocol::{CoreMessage, ResumeSnapshot};

/// Longest model id a session takes, in bytes.
pub const MAX_MODEL_ID_LEN: usize = 128;

const MAX_MESSAGE_ID_LEN: usize = 128;

const COMPOSE_MODEL_ENV: &str = "ANTHROPIC_MODEL";

pub(super) struct Provider {
    pub(super) kind: LlmProviderKind,
    pub(super) entry_id: String,
    pub(super) entry_model: Option<String>,
}

pub(super) struct LaunchInputs {
    pub(super) flags: Vec<String>,
    pub(super) provider: Provider,
    pub(super) model_pin: Option<String>,
    pub(super) model_picker: Option<serde_json::Value>,
    pub(super) effort_pin: Option<String>,
    pub(super) rendered_model: Option<String>,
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
    let is_anthropic = inputs.provider.kind.is_anthropic();
    let model = if is_anthropic {
        Some(
            launch_model_id(
                inputs.model_pin.as_deref(),
                request.model_override.as_deref(),
            )
            .map_err(refused)?,
        )
    } else {
        if let Some(model) = &request.model_override {
            log::info!(
                "ignoring the tab model override {model}: the active provider is not Anthropic"
            );
        }
        None
    };
    let launch_settings = is_anthropic
        .then(|| super::picker::picker_settings_arg(inputs.model_picker.as_ref()))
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
        launch_args: without_default_flags(inputs.flags),
        launch_settings,
        resume_snapshot,
    };
    Ok(Plan {
        start,
        provider: inputs.provider,
        spawn_impose,
    })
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
        return None;
    }
    let model = entry_model?;
    let expected = crate::model_id::wire_model_id(kind, entry_id, model);
    let observed = crate::model_id::normalize_observed(observed_model, entry_id);
    if observed == crate::model_id::normalize_observed(&expected, entry_id) {
        return None;
    }
    Some(expected)
}

fn launch_effort_level(effort_pin: Option<&str>) -> Option<String> {
    effort_pin
        .filter(|l| EFFORT_LEVELS.contains(l))
        .map(str::to_string)
}

/// Accepts the model ids Claude Code takes at launch: its aliases and `claude-` wire ids.
pub fn validate_launch_model(model: &str) -> Result<(), String> {
    if model.is_empty() {
        return Err("model id must not be empty".to_string());
    }
    if model.len() > MAX_MODEL_ID_LEN {
        return Err(format!("model id too long (max {MAX_MODEL_ID_LEN} chars)"));
    }
    let base = model.strip_suffix(ONE_MILLION_SUFFIX).unwrap_or(model);
    let alias = CLAUDE_CODE_MODEL_ALIASES.contains(&base);
    let claude_shaped = base.starts_with("claude-")
        && base
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.');
    if !alias && !claude_shaped {
        return Err(format!("not an Anthropic model id or alias: {model}"));
    }
    Ok(())
}

fn launch_model_id(pin: Option<&str>, model_override: Option<&str>) -> Result<String, String> {
    if let Some(model) = model_override {
        validate_launch_model(model)?;
        return Ok(model.to_string());
    }
    Ok(pin
        .filter(|m| validate_launch_model(m).is_ok())
        .map(str::to_string)
        .unwrap_or_else(|| DEFAULT_MODEL_ALIAS.to_string()))
}

/// Accepts a harness session id of the shape Claude Code writes: a lowercase UUID.
pub fn validate_session_id(id: &str) -> Result<(), String> {
    let parts: Vec<&str> = id.split('-').collect();
    if parts.len() != 5 {
        return Err("invalid session id: expected UUID format".to_string());
    }
    let expected_lens = [8, 4, 4, 4, 12];
    for (part, &expected_len) in parts.iter().zip(&expected_lens) {
        if part.len() != expected_len {
            return Err("invalid session id: wrong segment length".to_string());
        }
        if !part
            .chars()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
        {
            return Err("invalid session id: non-hex or uppercase character".to_string());
        }
    }
    Ok(())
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

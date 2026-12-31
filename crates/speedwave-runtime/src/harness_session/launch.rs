use super::session::{Resume, SessionRequest};
use super::OpenError;
use crate::compose::{SessionEnv, SessionSwitch};
use crate::config::{self, LlmProviderEntry, LlmProviderKind};
use crate::defaults::{resolve_model_alias, DEFAULT_FLAGS, DEFAULT_MODEL_ALIAS, EFFORT_LEVELS};
use crate::harness::{claude_code, HarnessPlugin};
use crate::llm_selection::TabStart;
use crate::runtime::LockedRuntime;
use speedwave_claude_code_adapter::CONTAINER_PROJECT_DIR;
use speedwave_harness_protocol::{CoreMessage, ResumeSnapshot};
use speedwave_llm_config::{ConversationPair, DefaultPair, PinnedDefault};
use std::path::Path;

const MAX_MESSAGE_ID_LEN: usize = 128;

const COMPOSE_MODEL_ENV: &str = "ANTHROPIC_MODEL";

pub(super) struct Provider {
    pub(super) kind: LlmProviderKind,
    pub(super) entry_id: String,
    pub(super) entry_model: Option<String>,
    pub(super) other_entries: Vec<String>,
}

/// What a start would run on, checked before anything is stopped for it.
pub struct CheckedStart {
    conversation: Option<ConversationPair>,
    plugin: &'static HarnessPlugin,
    switch: Option<SessionSwitch>,
}

impl CheckedStart {
    /// The pair the start runs on, when the project has one.
    pub fn conversation(&self) -> Option<&ConversationPair> {
        self.conversation.as_ref()
    }

    /// True when the configuration of the start needs no harness login, or the harness is signed in.
    pub fn check_signed_in(
        &self,
        runtime: &LockedRuntime,
        project: &str,
        ensure_healthy: impl FnOnce(&LockedRuntime, &str) -> anyhow::Result<()>,
    ) -> anyhow::Result<bool> {
        crate::harness::check_signed_in(
            self.plugin,
            runtime,
            project,
            self.switch.as_ref(),
            ensure_healthy,
        )
    }
}

impl Provider {
    fn of(entry: Option<&LlmProviderEntry>, listed: &[LlmProviderEntry]) -> Self {
        let (kind, entry_id, entry_model) = match entry {
            Some(entry) => (entry.kind, entry.id.clone(), entry.model.clone()),
            None => (
                LlmProviderKind::AnthropicOauth,
                config::ANTHROPIC_PROVIDER_ID.to_string(),
                None,
            ),
        };
        let other_entries = listed
            .iter()
            .map(|other| other.id.clone())
            .filter(|id| *id != entry_id)
            .collect();
        Self {
            kind,
            entry_id,
            entry_model,
            other_entries,
        }
    }

    pub(super) fn other_entry_of<'a>(&self, wire_id: &'a str) -> Option<(&'a str, &'a str)> {
        wire_id
            .split_once('/')
            .filter(|(prefix, _)| self.other_entries.iter().any(|id| id == prefix))
    }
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
    conversation: Option<ConversationPair>,
}

pub(super) struct Plan {
    pub(super) start: CoreMessage,
    pub(super) provider: Provider,
    pub(super) spawn_impose: Option<String>,
    pub(super) session_env: Option<SessionEnv>,
    pub(super) pinned: Option<PinnedDefault>,
    pub(super) conversation: Option<ConversationPair>,
}

/// Checks the pair and the model a start of the project asks for.
pub fn check_start(
    project: &str,
    asked: Option<&ConversationPair>,
    model_override: Option<&str>,
) -> Result<CheckedStart, OpenError> {
    let start = tab_start(project, asked)?;
    let (plugin, switch) = (start.plugin, start.switch.clone());
    let inputs = inputs_of(crate::consts::data_dir(), project, start);
    if inputs.provider.kind.is_anthropic() {
        launch_model(&inputs, model_override).map_err(OpenError::Refused)?;
    }
    Ok(CheckedStart {
        conversation: inputs.conversation,
        plugin,
        switch,
    })
}

pub(super) fn read_inputs(request: &SessionRequest) -> Result<LaunchInputs, OpenError> {
    let project = request.project.as_str();
    let start = tab_start(project, request.selection.as_ref())?;
    Ok(inputs_of(crate::consts::data_dir(), project, start))
}

fn tab_start(project: &str, asked: Option<&ConversationPair>) -> Result<TabStart, OpenError> {
    crate::llm_selection::tab_start(project, asked).map_err(|e| OpenError::Refused(e.to_string()))
}

fn inputs_of(data_dir: &Path, project: &str, start: TabStart) -> LaunchInputs {
    let entry = start
        .switch
        .as_ref()
        .map(|switch| &switch.entry)
        .or(start.applied.active_provider());
    let provider = Provider::of(entry, &start.applied.providers);
    let conversation = start
        .conversation
        .map(|conversation| served_on(conversation, entry));
    let rendered_model = if start.switch.is_some() || provider.kind.is_anthropic() {
        None
    } else {
        crate::compose::rendered_service_env_in(
            data_dir,
            project,
            crate::consts::CLAUDE_COMPOSE_SERVICE,
            COMPOSE_MODEL_ENV,
        )
    };
    let (flags, session_env) = match start.switch {
        Some(switch) => (switch.flags, Some(switch.env)),
        None => (start.flags, None),
    };
    LaunchInputs {
        flags,
        provider,
        model_pin: crate::claude_settings::get_model_pin(data_dir, project),
        model_picker: crate::claude_settings::get_model_picker(data_dir, project),
        effort_pin: start.effort_pin,
        rendered_model,
        session_env,
        pinned: start.pinned,
        conversation,
    }
}

fn served_on(conversation: ConversationPair, entry: Option<&LlmProviderEntry>) -> ConversationPair {
    match entry.filter(|entry| !entry.kind.is_anthropic()) {
        Some(entry) => ConversationPair {
            pair: DefaultPair {
                model: entry.model.clone(),
                ..conversation.pair
            },
            context_tokens: entry.context_tokens,
        },
        None => conversation,
    }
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
        Some(launch_model(&inputs, request.model_override.as_deref()).map_err(refused)?)
    } else {
        if let Some(model) = &request.model_override {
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
    let conversation = inputs.conversation.map(|conversation| match &model {
        Some(model) => conversation.on_model(
            &conversation.pair.configuration_id,
            &resolve_model_alias(model),
            None,
        ),
        None => conversation,
    });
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
        conversation,
    })
}

fn launch_model(inputs: &LaunchInputs, tab_model: Option<&str>) -> Result<String, String> {
    let pinned = inputs.pinned.as_ref();
    let asked = tab_model
        .or(inputs
            .conversation
            .as_ref()
            .and_then(|conversation| conversation.pair.model.as_deref()))
        .or(pinned.and_then(PinnedDefault::model));
    let model = launch_model_id(inputs.model_pin.as_deref(), asked)?;
    match pinned {
        Some(pin) => pin
            .model_to_run(Some(&model))
            .map(|allowed| allowed.unwrap_or(&model).to_string())
            .map_err(|departure| departure.to_string()),
        None => Ok(model),
    }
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

use super::session::SessionRequest;
use super::OpenError;
use crate::compose::{SessionEnv, SessionProvider};
use crate::config::{LlmConfig, LlmProviderEntry, LlmProviderKind};
use crate::defaults::{resolve_model_alias, DEFAULT_FLAGS, DEFAULT_MODEL_ALIAS, EFFORT_LEVELS};
use crate::harness::claude_code;
use crate::llm_selection::{running_container, LeftPair, SettledPair, Start, TabStart};
use crate::runtime::LockedRuntime;
use speedwave_claude_code_adapter::CONTAINER_PROJECT_DIR;
use speedwave_harness_protocol::CoreMessage;
use speedwave_llm_config::{ConversationPair, PinnedDefault};
use std::path::Path;

const MAX_MESSAGE_ID_LEN: usize = 128;

pub(super) struct Provider {
    pub(super) kind: LlmProviderKind,
    pub(super) entry_id: String,
    pub(super) entry_model: Option<String>,
    pub(super) other_entries: Vec<(String, LlmProviderKind)>,
}

/// A start that passed its checks.
pub struct CheckedStart {
    project: String,
    settled: SettledPair,
    left: Option<LeftPair>,
    inputs: LaunchInputs,
}

struct Resumed {
    session_id: String,
    at_message: Option<String>,
}

struct LaunchInputs {
    model: Option<String>,
    launch_settings: Option<String>,
    effort: Option<String>,
    resume: Option<Resumed>,
    pinned: Option<PinnedDefault>,
}

pub(super) struct Plan {
    pub(super) project: String,
    pub(super) start: CoreMessage,
    pub(super) provider: Provider,
    pub(super) spawn_impose: Option<String>,
    pub(super) session_env: Option<SessionEnv>,
    pub(super) pinned: Option<PinnedDefault>,
    pub(super) conversation: ConversationPair,
}

/// Checks what a session starts.
pub fn check_start(project: &str, start: &Start) -> Result<CheckedStart, OpenError> {
    let resume = resumed(start).map_err(OpenError::Refused)?;
    let checked = crate::llm_selection::tab_start(project, start).map_err(refused)?;
    CheckedStart::of(crate::consts::data_dir(), project, checked, resume)
}

impl CheckedStart {
    /// Why the start left the pair it was asked for.
    pub fn left(&self) -> Option<&LeftPair> {
        self.left.as_ref()
    }

    /// The configuration the start runs on.
    pub fn configuration_id(&self) -> &str {
        self.settled.conversation.configuration_id()
    }

    /// The conversation the start continues.
    pub fn continues(&self) -> Option<&str> {
        let resume = self.inputs.resume.as_ref();
        resume.map(|resume| resume.session_id.as_str())
    }

    /// The message the start continues from.
    pub fn at_message(&self) -> Option<&str> {
        let resume = self.inputs.resume.as_ref();
        resume.and_then(|resume| resume.at_message.as_deref())
    }

    /// Whether the sign-in of the start is in order.
    pub fn check_signed_in(
        &self,
        runtime: &LockedRuntime,
        ensure_healthy: impl FnOnce(&LockedRuntime, &str) -> anyhow::Result<()>,
    ) -> anyhow::Result<bool> {
        crate::harness::check_signed_in(
            self.settled.plugin,
            runtime,
            &self.project,
            self.settled.entry.kind,
            |runtime, container| {
                ensure_healthy(runtime, container)?;
                Ok(self.served_now()?.exec_env())
            },
        )
    }

    pub(super) fn into_plan(self, request: &SessionRequest) -> Result<Plan, OpenError> {
        let container = running_container(crate::consts::data_dir(), &self.project);
        let served = self.settled.served_by(&container).map_err(refused)?;
        Ok(self.planned(served, container.unrecorded_model(), request))
    }

    fn of(
        data_dir: &Path,
        project: &str,
        start: TabStart,
        resume: Option<Resumed>,
    ) -> Result<Self, OpenError> {
        let TabStart {
            settled,
            left,
            effort_pin,
            pinned,
        } = start;
        let is_anthropic = settled.entry.kind.is_anthropic();
        let model = is_anthropic
            .then(|| {
                let saved = crate::llm_selection::saved_model_in(data_dir, project);
                launch_model(&settled.conversation, pinned.as_ref(), saved.as_deref())
            })
            .transpose()
            .map_err(OpenError::Refused)?;
        let launch_settings = is_anthropic
            .then(|| {
                let saved = crate::claude_settings::get_model_picker(data_dir, project);
                claude_code().picker_settings(saved.as_ref())
            })
            .flatten();
        Ok(Self {
            project: project.to_string(),
            settled: running_model(settled, model.as_deref()),
            left,
            inputs: LaunchInputs {
                model,
                launch_settings,
                effort: launch_effort_level(effort_pin.as_deref()),
                resume,
                pinned,
            },
        })
    }

    fn served_now(&self) -> Result<SessionProvider, OpenError> {
        self.settled
            .served_by(&running_container(crate::consts::data_dir(), &self.project))
            .map_err(refused)
    }

    fn planned(
        self,
        served: SessionProvider,
        rendered_model: Option<&str>,
        request: &SessionRequest,
    ) -> Plan {
        let provider = Provider::of(&served.entry, &self.settled.llm);
        let spawn_impose = rendered_model
            .filter(|_| served.env.is_none())
            .and_then(|rendered| {
                soft_impose_target(
                    provider.kind,
                    &provider.entry_id,
                    provider.entry_model.as_deref(),
                    rendered,
                )
            });
        let resume_snapshot = self
            .inputs
            .resume
            .as_ref()
            .and(request.resume_snapshot.clone().map(Box::new));
        let (resume_session_id, resume_at_message) = match self.inputs.resume {
            Some(resume) => (Some(resume.session_id), resume.at_message),
            None => (None, None),
        };
        Plan {
            project: self.project,
            start: CoreMessage::StartSession {
                model: self.inputs.model,
                effort: self.inputs.effort,
                resume_session_id,
                resume_at_message,
                working_dir: CONTAINER_PROJECT_DIR.to_string(),
                launch_args: without_default_flags(served.flags)
                    .into_iter()
                    .chain(request.launch_args.iter().cloned())
                    .collect(),
                launch_settings: self.inputs.launch_settings,
                resume_snapshot,
            },
            provider,
            spawn_impose,
            session_env: served.env,
            pinned: self.inputs.pinned,
            conversation: self.settled.conversation,
        }
    }
}

impl Provider {
    fn of(entry: &LlmProviderEntry, llm: &LlmConfig) -> Self {
        Self {
            kind: entry.kind,
            entry_id: entry.id.clone(),
            entry_model: entry.model.clone(),
            other_entries: llm
                .providers
                .iter()
                .filter(|other| other.id != entry.id)
                .map(|other| (other.id.clone(), other.kind))
                .collect(),
        }
    }

    pub(super) fn other_entry_of<'a>(
        &self,
        wire_id: &'a str,
    ) -> Option<(&'a str, LlmProviderKind, &'a str)> {
        let (prefix, model) = wire_id.split_once('/')?;
        self.other_entries
            .iter()
            .find(|(id, _)| id == prefix)
            .map(|(_, kind)| (prefix, *kind, model))
    }
}

fn refused(error: crate::llm_selection::SelectionError) -> OpenError {
    OpenError::Refused(error.to_string())
}

fn resumed(start: &Start) -> Result<Option<Resumed>, String> {
    match start {
        Start::NewChat { .. } => Ok(None),
        Start::Continue {
            conversation,
            at_message,
            ..
        } => {
            validate_session_id(conversation.session_id())?;
            at_message.as_deref().map_or(Ok(()), validate_message_id)?;
            Ok(Some(Resumed {
                session_id: conversation.session_id().to_string(),
                at_message: at_message.clone(),
            }))
        }
    }
}

fn running_model(settled: SettledPair, model: Option<&str>) -> SettledPair {
    let conversation = match model {
        Some(model) => settled.conversation.on_model(
            settled.conversation.configuration_id(),
            &resolve_model_alias(model),
            None,
        ),
        None => settled.conversation,
    };
    SettledPair {
        conversation,
        ..settled
    }
}

fn launch_model(
    conversation: &ConversationPair,
    pinned: Option<&PinnedDefault>,
    saved: Option<&str>,
) -> Result<String, String> {
    let model = conversation
        .model()
        .or(pinned.and_then(PinnedDefault::model))
        .or(saved)
        .unwrap_or(DEFAULT_MODEL_ALIAS);
    claude_code().validate_model(model)?;
    match pinned {
        Some(pin) => pin
            .model_to_run(Some(model))
            .map(|allowed| allowed.unwrap_or(model).to_string())
            .map_err(|departure| departure.to_string()),
        None => Ok(model.to_string()),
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

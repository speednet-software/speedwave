use crate::compose::SessionSwitch;
use crate::config::{LlmConfig, ResolvedClaudeConfig};
use crate::defaults::{resolve_model_alias, ANTHROPIC_MODELS, DEFAULT_MODEL_ALIAS};
use crate::feature_flags::Feature;
use crate::harness::{HarnessPlugin, Interactive};
use crate::runtime::LockedRuntime;
use crate::settings::{self, Layers, LlmSettings, ProjectSettings};
use speedwave_llm_config::{
    Configuration, ConversationPair, DefaultPair, EnabledHarnesses, HarnessChoice, Kind,
    ModelUnavailable, Pair, Pairs, PinDeparture, PinnedDefault, ResolveError, CLAUDE_CODE_HARNESS,
};
use std::path::Path;

const NOT_AVAILABLE: &str =
    "this harness, model and configuration cannot be started in the project";

const MODEL_FLAG: &str = "--model";

const ROUTED_MODEL_ENV: &str = "ANTHROPIC_CUSTOM_MODEL_OPTION";

/// Why a pair cannot be listed, resolved or stored.
#[derive(Debug)]
pub enum SelectionError {
    /// The request names no single pair.
    Resolve(ResolveError),
    /// The pair is not one the project can start.
    NotAvailable,
    /// The request needs a default pair and the project has none.
    NoDefault,
    /// The harness is known and cannot start a session.
    HarnessCannotStart(String),
    /// The running project cannot serve a session on the configuration.
    NotServed {
        /// Id of the configuration asked for.
        configuration: String,
        /// Why the project cannot serve it.
        reason: String,
    },
    /// An organization policy sets the pair of the project and the pair departs from it.
    PinnedByPolicy(PinDeparture),
    /// The settings cannot be read or written.
    Settings(String),
}

impl std::fmt::Display for SelectionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Resolve(error) => write!(f, "{error}"),
            Self::NotAvailable => f.write_str(NOT_AVAILABLE),
            Self::NoDefault => f.write_str("the project has no default pair that can be started"),
            Self::HarnessCannotStart(harness) => {
                f.write_str(&crate::harness::cannot_start_sessions(harness))
            }
            Self::NotServed { reason, .. } => f.write_str(reason),
            Self::PinnedByPolicy(departure) => write!(f, "{departure}"),
            Self::Settings(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for SelectionError {}

/// The harness plugin and the flags of an interactive session.
pub struct InteractiveLaunch {
    /// The harness plugin.
    pub plugin: &'static HarnessPlugin,
    flags: Vec<String>,
    switch: Option<SessionSwitch>,
}

impl InteractiveLaunch {
    /// The session in the harness terminal.
    pub fn interactive(&self, project_flags: &[String], extra: &[String]) -> Interactive {
        let base = self
            .switch
            .as_ref()
            .map_or(project_flags, |switch| switch.flags.as_slice());
        let flags: Vec<String> = base
            .iter()
            .chain(&self.flags)
            .chain(extra)
            .cloned()
            .collect();
        match &self.switch {
            Some(switch) => Interactive::session_on(self.plugin, &switch.env, &flags),
            None => Interactive::session(self.plugin, &flags),
        }
    }

    /// True when the configuration of the session needs no harness login, or the harness is signed in.
    pub fn check_signed_in(&self, runtime: &LockedRuntime, project: &str) -> anyhow::Result<bool> {
        crate::harness::check_signed_in(
            self.plugin,
            runtime,
            project,
            self.switch.as_ref(),
            |_, _| Ok(()),
        )
    }
}

pub(crate) struct TabStart {
    pub(crate) plugin: &'static HarnessPlugin,
    pub(crate) conversation: Option<ConversationPair>,
    pub(crate) switch: Option<SessionSwitch>,
    pub(crate) applied: LlmConfig,
    pub(crate) flags: Vec<String>,
    pub(crate) effort_pin: Option<String>,
    pub(crate) pinned: Option<PinnedDefault>,
}

struct Project<'a> {
    data_dir: &'a Path,
    name: &'a str,
    layers: Layers,
    settings: ProjectSettings,
    experimental: bool,
}

/// Every pair the project can start.
pub fn available_pairs(project: &str) -> Result<Pairs, SelectionError> {
    available_pairs_in(crate::consts::data_dir(), project)
}

fn available_pairs_in(data_dir: &Path, project: &str) -> Result<Pairs, SelectionError> {
    Ok(Project::read(data_dir, project)?.pairs())
}

/// The default pair of the project that can be started.
pub fn default_pair(project: &str) -> Result<Option<DefaultPair>, SelectionError> {
    default_pair_in(crate::consts::data_dir(), project)
}

fn default_pair_in(data_dir: &Path, project: &str) -> Result<Option<DefaultPair>, SelectionError> {
    let project = Project::read(data_dir, project)?;
    Ok(project.default_pair(&project.pairs()))
}

/// Stores the default pair of the project.
pub fn set_default_pair(project: &str, pair: &DefaultPair) -> Result<(), SelectionError> {
    set_default_pair_in(crate::consts::data_dir(), project, pair)
}

fn set_default_pair_in(
    data_dir: &Path,
    project: &str,
    pair: &DefaultPair,
) -> Result<(), SelectionError> {
    if !available_pairs_in(data_dir, project)?.contains(pair) {
        return Err(SelectionError::NotAvailable);
    }
    store_default_pair_in(data_dir, project, pair)
}

fn store_default_pair_in(
    data_dir: &Path,
    project: &str,
    pair: &DefaultPair,
) -> Result<(), SelectionError> {
    let mut account_default = false;
    settings::update_in(data_dir, project, |settings| {
        account_default = pair.model.is_none() && is_of_an_account(settings, pair);
        if let Some(section) = settings.llm.as_mut() {
            section.set_default_pair(pair.clone());
        }
    })
    .map_err(unreadable)?;
    if account_default {
        crate::claude_settings::clear_model_pin(data_dir, project)
            .map_err(SelectionError::Settings)?;
    }
    Ok(())
}

/// The model saved in the harness of the project, which an account default starts.
pub fn saved_model(project: &str) -> Option<String> {
    saved_model_in(crate::consts::data_dir(), project).map(|model| resolve_model_alias(&model))
}

pub(crate) fn saved_model_in(data_dir: &Path, project: &str) -> Option<String> {
    crate::claude_settings::get_model_pin(data_dir, project)
        .filter(|model| model != DEFAULT_MODEL_ALIAS)
        .filter(|model| crate::harness::claude_code().validate_model(model).is_ok())
}

/// The harnesses the pickers list, each with its models or the reason it cannot start.
pub fn harness_choices(project: &str) -> Result<Vec<HarnessChoice>, SelectionError> {
    harness_choices_in(crate::consts::data_dir(), project)
}

fn harness_choices_in(
    data_dir: &Path,
    project: &str,
) -> Result<Vec<HarnessChoice>, SelectionError> {
    Project::read(data_dir, project)?.harness_choices()
}

pub(crate) fn tab_start(
    project: &str,
    asked: Option<&ConversationPair>,
) -> Result<TabStart, SelectionError> {
    Project::read(crate::consts::data_dir(), project)?.tab_start(asked)
}

/// The session a harness and model request starts.
pub fn interactive_launch(
    project: &str,
    harness: Option<&str>,
    model: Option<&str>,
) -> Result<InteractiveLaunch, SelectionError> {
    interactive_launch_in(crate::consts::data_dir(), project, harness, model)
}

fn interactive_launch_in(
    data_dir: &Path,
    project: &str,
    harness: Option<&str>,
    model: Option<&str>,
) -> Result<InteractiveLaunch, SelectionError> {
    Project::read(data_dir, project)?.interactive_launch(harness, model)
}

/// The listed pair the default names.
pub fn default_choice(project: &str) -> Result<Option<Pair>, SelectionError> {
    default_choice_in(crate::consts::data_dir(), project)
}

fn default_choice_in(data_dir: &Path, project: &str) -> Result<Option<Pair>, SelectionError> {
    let project = Project::read(data_dir, project)?;
    let pairs = project.pairs();
    Ok(project.default_pair(&pairs).and_then(|pair| {
        pairs.matching(&pair).map(|listed| Pair {
            model: pair.model.clone(),
            ..listed.clone()
        })
    }))
}

/// Makes a harness and a model the default pair.
pub fn set_default_selection(
    project: &str,
    harness: &str,
    model: &str,
) -> Result<DefaultPair, SelectionError> {
    set_default_selection_in(crate::consts::data_dir(), project, harness, model)
}

fn set_default_selection_in(
    data_dir: &Path,
    project: &str,
    harness: &str,
    model: &str,
) -> Result<DefaultPair, SelectionError> {
    let selection = resolve_selection_in(data_dir, project, harness, model)?;
    store_default_pair_in(data_dir, project, &selection)?;
    Ok(selection)
}

fn resolve_selection_in(
    data_dir: &Path,
    project: &str,
    harness: &str,
    model: &str,
) -> Result<DefaultPair, SelectionError> {
    let project = Project::read(data_dir, project)?;
    project
        .pairs()
        .resolve(harness, model)
        .map(Pair::to_default)
        .map_err(|error| refusal_of(error, project.experimental))
}

impl<'a> Project<'a> {
    fn read(data_dir: &'a Path, name: &'a str) -> Result<Self, SelectionError> {
        settings::layers_in(data_dir, name)
            .map(|layers| Self::of(data_dir, name, layers))
            .map_err(unreadable)
    }

    fn of(data_dir: &'a Path, name: &'a str, layers: Layers) -> Self {
        let mut settings = layers.project.settings.clone();
        crate::llm_policy::restrict_settings(&mut settings, &layers.limits);
        Self {
            data_dir,
            name,
            experimental: layers
                .machine
                .settings
                .feature_enabled(Feature::ExperimentalHarnesses),
            settings,
            layers,
        }
    }

    fn harness_choices(&self) -> Result<Vec<HarnessChoice>, SelectionError> {
        let pairs = self.pairs();
        let applied = self.resolved()?.llm;
        let saved =
            saved_model_in(self.data_dir, self.name).map(|saved| resolve_model_alias(&saved));
        Ok(self.choices(&pairs, saved.as_deref(), |pair| {
            self.choice_to_run(&pairs, pair)
                .and_then(|_| startable(&pair.to_default().into(), &applied))
                .err()
                .map(unavailable)
        }))
    }

    fn choice_to_run(&self, pairs: &Pairs, choice: &Pair) -> Result<(), SelectionError> {
        let pinned = self.layers.project.pinned_default();
        let pinned_model = pinned.as_ref().and_then(PinnedDefault::model);
        self.pair_to_run(pairs, Some(choice.to_default()))?;
        match pinned_model.filter(|_| choice.model.is_none()) {
            Some(model) => Err(SelectionError::PinnedByPolicy(PinDeparture::Model(
                model.to_string(),
            ))),
            None => Ok(()),
        }
    }

    fn tab_start(&self, asked: Option<&ConversationPair>) -> Result<TabStart, SelectionError> {
        let conversation = match asked {
            Some(asked) => Some(self.launch_selection(asked)?),
            None => self
                .pair_to_run(&self.pairs(), None)?
                .map(ConversationPair::from),
        };
        let resolved = self.resolved()?;
        let (plugin, switch) = match &conversation {
            Some(conversation) => self.served_now(conversation, &resolved.llm)?,
            None => (crate::harness::claude_code(), None),
        };
        Ok(TabStart {
            plugin,
            conversation,
            switch,
            applied: resolved.llm,
            flags: resolved.flags,
            effort_pin: self.settings.effort_pin.clone(),
            pinned: self.layers.project.pinned_default(),
        })
    }

    fn launch_selection(
        &self,
        asked: &ConversationPair,
    ) -> Result<ConversationPair, SelectionError> {
        let pairs = self.pairs();
        self.pair_to_run(&pairs, Some(asked.pair.clone()))?
            .filter(|pair| pairs.can_run(pair) || self.runs_anthropic_model(&pairs, pair))
            .map(|pair| ConversationPair {
                pair,
                context_tokens: asked.context_tokens,
            })
            .ok_or(SelectionError::NotAvailable)
    }

    fn interactive_launch(
        &self,
        harness: Option<&str>,
        model: Option<&str>,
    ) -> Result<InteractiveLaunch, SelectionError> {
        let pairs = self.pairs();
        let default = self.pair_to_run(&pairs, None)?;
        let model = model.filter(|model| !self.asks_for_pinned_model(model));
        let selection = match (harness, model) {
            (None, None) => default,
            _ => {
                let asked = self.requested(&pairs, default.as_ref(), harness, model)?;
                self.pair_to_run(&pairs, Some(asked))?
            }
        };
        match selection {
            None => Ok(InteractiveLaunch {
                plugin: crate::harness::claude_code(),
                flags: Vec::new(),
                switch: None,
            }),
            Some(selection) => {
                let conversation = selection.into();
                let applied = self.resolved()?.llm;
                let (plugin, switch) = self.served_now(&conversation, &applied)?;
                Ok(launch_of(&conversation, &applied, plugin, switch))
            }
        }
    }

    fn served_now(
        &self,
        conversation: &ConversationPair,
        applied: &LlmConfig,
    ) -> Result<(&'static HarnessPlugin, Option<SessionSwitch>), SelectionError> {
        let (plugin, switch) = startable(conversation, applied)?;
        let switch = switch.or_else(|| {
            crate::compose::switch_from_stale_container(
                applied,
                conversation,
                self.rendered_model().as_deref(),
            )
        });
        Ok((plugin, switch))
    }

    fn pairs(&self) -> Pairs {
        pairs_for(&self.settings, self.experimental)
    }

    fn choices(
        &self,
        pairs: &Pairs,
        saved: Option<&str>,
        unavailable: impl Fn(&Pair) -> Option<ModelUnavailable>,
    ) -> Vec<HarnessChoice> {
        let descriptions = crate::harness::registered_descriptions();
        pairs.choices(
            &EnabledHarnesses::of(&descriptions, self.experimental),
            saved,
            unavailable,
        )
    }

    fn runs_anthropic_model(&self, pairs: &Pairs, pair: &DefaultPair) -> bool {
        let any_model = DefaultPair {
            model: None,
            ..pair.clone()
        };
        let model = pair.model.as_deref().unwrap_or(DEFAULT_MODEL_ALIAS);
        is_of_an_account(&self.settings, pair)
            && pairs.contains(&any_model)
            && crate::harness::registered_plugin(&pair.harness)
                .is_some_and(|plugin| plugin.validate_model(model).is_ok())
    }

    fn default_pair(&self, pairs: &Pairs) -> Option<DefaultPair> {
        self.pair_to_run(pairs, None).ok().flatten()
    }

    fn pair_to_run(
        &self,
        pairs: &Pairs,
        asked: Option<DefaultPair>,
    ) -> Result<Option<DefaultPair>, SelectionError> {
        match self.layers.project.pinned_default() {
            Some(pin) => pin
                .pair_to_run(pairs, asked.as_ref())
                .map(Some)
                .map_err(SelectionError::PinnedByPolicy),
            None => Ok(asked.or_else(|| self.stored_default(pairs))),
        }
    }

    fn stored_default(&self, pairs: &Pairs) -> Option<DefaultPair> {
        self.settings
            .llm
            .as_ref()
            .and_then(LlmSettings::default_pair)
            .filter(|pair| pairs.contains(pair))
            .cloned()
    }

    fn asks_for_pinned_model(&self, model: &str) -> bool {
        model == DEFAULT_MODEL_ALIAS
            && self
                .layers
                .project
                .pinned_default()
                .is_some_and(|pin| pin.model().is_some())
    }

    fn resolved(&self) -> Result<ResolvedClaudeConfig, SelectionError> {
        crate::config::resolve_layers(self.data_dir, self.name, &self.layers)
            .map(|(resolved, _)| resolved)
            .map_err(|e| SelectionError::Settings(format!("{e:#}")))
    }

    fn rendered_model(&self) -> Option<String> {
        crate::compose::rendered_service_env_in(
            self.data_dir,
            self.name,
            crate::consts::CLAUDE_COMPOSE_SERVICE,
            ROUTED_MODEL_ENV,
        )
    }

    fn requested(
        &self,
        pairs: &Pairs,
        default: Option<&DefaultPair>,
        harness: Option<&str>,
        model: Option<&str>,
    ) -> Result<DefaultPair, SelectionError> {
        let harness = harness
            .or(default.map(|pair| pair.harness.as_str()))
            .ok_or(SelectionError::NoDefault)?;
        pairs
            .requested(harness, model, default)
            .map_err(|error| refusal_of(error, self.experimental))
    }
}

fn unreadable(error: settings::SettingsError) -> SelectionError {
    SelectionError::Settings(error.to_string())
}

fn refusal_of(error: ResolveError, experimental: bool) -> SelectionError {
    match error.naming_the_flag(&crate::harness::registered_descriptions(), experimental) {
        ResolveError::HarnessUnavailable(harness) => SelectionError::HarnessCannotStart(harness),
        named => SelectionError::Resolve(named),
    }
}

fn unavailable(refusal: SelectionError) -> ModelUnavailable {
    ModelUnavailable {
        reason: refusal.to_string(),
        by_policy: matches!(refusal, SelectionError::PinnedByPolicy(_)),
    }
}

fn launch_of(
    conversation: &ConversationPair,
    applied: &LlmConfig,
    plugin: &'static HarnessPlugin,
    switch: Option<SessionSwitch>,
) -> InteractiveLaunch {
    let kind = switch
        .as_ref()
        .map(|switch| &switch.entry)
        .or(applied.active_provider())
        .map(|entry| Kind::from(entry.kind));
    let model = kind.and_then(|kind| conversation.pair.model_to_pass(kind));
    InteractiveLaunch {
        plugin,
        flags: model_flags(model),
        switch,
    }
}

fn startable(
    conversation: &ConversationPair,
    applied: &LlmConfig,
) -> Result<(&'static HarnessPlugin, Option<SessionSwitch>), SelectionError> {
    let DefaultPair {
        harness,
        configuration_id,
        ..
    } = &conversation.pair;
    let plugin = crate::harness::registered_plugin(harness)
        .ok_or_else(|| SelectionError::HarnessCannotStart(harness.clone()))?;
    let switch = crate::compose::session_switch(applied, conversation).map_err(|refusal| {
        SelectionError::NotServed {
            configuration: configuration_id.clone(),
            reason: refusal.to_string(),
        }
    })?;
    Ok((plugin, switch))
}

fn model_flags(model: Option<&str>) -> Vec<String> {
    model
        .map(|model| vec![MODEL_FLAG.to_string(), model.to_string()])
        .unwrap_or_default()
}

fn pairs_for(settings: &ProjectSettings, experimental: bool) -> Pairs {
    let descriptions = crate::harness::registered_descriptions();
    let enabled = EnabledHarnesses::of(&descriptions, experimental);
    Pairs::of(&enabled, &configurations_of(settings), models_of)
}

pub(crate) fn configurations_of(settings: &ProjectSettings) -> Vec<Configuration> {
    match (&settings.llm, settings.llm_view()) {
        (Some(section), _) => section.configurations().to_vec(),
        (None, Some(view)) => LlmSettings::from_config(&view).configurations().to_vec(),
        (None, None) => Vec::new(),
    }
}

fn is_of_an_account(settings: &ProjectSettings, pair: &DefaultPair) -> bool {
    configurations_of(settings)
        .iter()
        .any(|entry| entry.id == pair.configuration_id && entry.kind.is_anthropic())
}

fn models_of(harness: &str, configuration: &Configuration) -> Vec<String> {
    if harness == CLAUDE_CODE_HARNESS && configuration.kind.is_anthropic() {
        ANTHROPIC_MODELS.iter().map(|m| m.id.to_string()).collect()
    } else {
        configuration.model.iter().cloned().collect()
    }
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "test assertions may unwrap freely")]
mod tests {
    use super::*;
    use crate::config::{LlmActive, LlmConfig, LlmProviderEntry, LlmProviderKind};
    use crate::settings::layers_under_policy;

    fn entry(id: &str, kind: LlmProviderKind, model: Option<&str>) -> LlmProviderEntry {
        LlmProviderEntry {
            id: id.into(),
            kind,
            base_url: Some("http://host.docker.internal:9000".into()),
            model: model.map(Into::into),
            has_api_key: false,
            context_tokens: None,
            has_custom_headers: false,
        }
    }

    fn registered_project(dir: &Path) {
        settings::register_project_in(dir, "acme", "/tmp/acme").unwrap();
    }

    fn migrated_project(dir: &Path) {
        registered_project(dir);
        let view = LlmConfig {
            providers: vec![
                entry("anthropic", LlmProviderKind::AnthropicOauth, None),
                entry("openrouter", LlmProviderKind::OpenRouter, Some("vendor/x")),
            ],
            active: Some(LlmActive {
                provider_id: "anthropic".into(),
                model: None,
            }),
            ..Default::default()
        };
        settings::update_in(dir, "acme", |s| s.set_llm_view(&view)).unwrap();
    }

    fn texts(pairs: &Pairs) -> Vec<String> {
        pairs
            .all()
            .iter()
            .map(|p| {
                format!(
                    "{}/{}/{}",
                    p.harness,
                    p.model.as_deref().unwrap_or("-"),
                    p.configuration_id
                )
            })
            .collect()
    }

    #[test]
    fn a_migrated_project_lists_claude_code_on_the_anthropic_models_and_the_stored_model() {
        let dir = tempfile::tempdir().unwrap();
        migrated_project(dir.path());

        let pairs = available_pairs_in(dir.path(), "acme").unwrap();

        let listed = texts(&pairs);
        let first = ANTHROPIC_MODELS[0].id;
        assert!(
            listed.contains(&format!("claude-code/{first}/anthropic")),
            "{listed:?}"
        );
        assert!(
            listed.contains(&"claude-code/vendor/x/openrouter".to_string()),
            "{listed:?}"
        );
        assert!(
            listed.iter().all(|p| p.starts_with("claude-code/")),
            "{listed:?}"
        );
    }

    #[test]
    fn a_stored_model_that_is_no_model_id_keeps_the_project_readable_and_starts_nothing() {
        let dir = tempfile::tempdir().unwrap();
        migrated_project(dir.path());
        settings::migrate_project_file(dir.path(), "acme", |file| {
            file["llm"]["configurations"][1]["model"] = "vendor/$(id)".into();
            true
        })
        .unwrap();

        let choices = harness_choices_in(dir.path(), "acme").unwrap();

        let stored = choices[0]
            .models
            .iter()
            .find(|choice| choice.configuration_id == "openrouter")
            .unwrap();
        assert!(stored
            .unavailable
            .as_ref()
            .is_some_and(|why| why.reason.contains("is not a model id")));
    }

    #[test]
    fn a_project_without_configurations_lists_nothing() {
        let dir = tempfile::tempdir().unwrap();
        registered_project(dir.path());

        let pairs = available_pairs_in(dir.path(), "acme").unwrap();

        assert!(pairs.all().is_empty());
    }

    #[test]
    fn a_model_resolves_to_the_launch_selection_of_its_configuration() {
        let dir = tempfile::tempdir().unwrap();
        migrated_project(dir.path());

        let first = ANTHROPIC_MODELS[0].id;
        let routed = resolve_selection_in(dir.path(), "acme", "claude-code", "vendor/x").unwrap();
        let native = resolve_selection_in(
            dir.path(),
            "acme",
            "claude-code",
            &format!("{first}@anthropic"),
        )
        .unwrap();

        assert_eq!(routed.configuration_id, "openrouter");
        assert_eq!(routed.model.as_deref(), Some("vendor/x"));
        assert_eq!(native.configuration_id, "anthropic");
        assert_eq!(native.model.as_deref(), Some(first));
    }

    #[test]
    fn an_unknown_harness_is_refused_with_its_reason() {
        let dir = tempfile::tempdir().unwrap();
        migrated_project(dir.path());

        let error = resolve_selection_in(dir.path(), "acme", "codex", "gpt-5.5").unwrap_err();

        assert_eq!(
            error.to_string(),
            "the harness 'codex' cannot start sessions yet; only Claude Code does"
        );
    }

    #[test]
    fn the_default_pair_is_stored_only_for_a_pair_the_project_can_start() {
        let dir = tempfile::tempdir().unwrap();
        migrated_project(dir.path());
        let routed = DefaultPair {
            harness: "claude-code".into(),
            model: Some("vendor/x".into()),
            configuration_id: "openrouter".into(),
        };
        let unknown = DefaultPair {
            harness: "claude-code".into(),
            model: Some("nothing".into()),
            configuration_id: "openrouter".into(),
        };

        assert!(matches!(
            set_default_pair_in(dir.path(), "acme", &unknown),
            Err(SelectionError::NotAvailable)
        ));
        set_default_pair_in(dir.path(), "acme", &routed).unwrap();

        assert_eq!(default_pair_in(dir.path(), "acme").unwrap(), Some(routed));
    }

    #[test]
    fn a_migrated_default_is_still_the_default_pair() {
        let dir = tempfile::tempdir().unwrap();
        migrated_project(dir.path());

        let default = default_pair_in(dir.path(), "acme").unwrap().unwrap();

        assert_eq!(default.harness, "claude-code");
        assert_eq!(default.configuration_id, "anthropic");
    }

    #[test]
    fn the_picker_lists_claude_code_with_each_model_and_the_name_of_its_configuration() {
        let dir = tempfile::tempdir().unwrap();
        migrated_project(dir.path());

        let choices = harness_choices_in(dir.path(), "acme").unwrap();

        assert_eq!(choices.len(), 1);
        let claude_code = &choices[0];
        assert_eq!(claude_code.slug, "claude-code");
        assert_eq!(claude_code.name, "Claude Code");
        assert!(claude_code.unavailable.is_none());
        let routed = claude_code
            .models
            .iter()
            .find(|m| m.model.as_deref() == Some("vendor/x"))
            .unwrap();
        assert_eq!(routed.configuration_id, "openrouter");
        assert_eq!(routed.configuration_name, "OpenRouter");
        let first = ANTHROPIC_MODELS[0].id;
        assert!(claude_code.models.iter().any(|m| {
            m.model.as_deref() == Some(first) && m.configuration_name == "Anthropic subscription"
        }));
    }

    #[test]
    fn a_project_without_configurations_gets_claude_code_as_unavailable_with_the_kinds_it_needs() {
        let dir = tempfile::tempdir().unwrap();
        registered_project(dir.path());

        let choices = harness_choices_in(dir.path(), "acme").unwrap();

        let unavailable = choices[0].unavailable.as_ref().unwrap();
        assert!(choices[0].models.is_empty());
        assert!(unavailable
            .reason
            .starts_with("needs Anthropic subscription"));
    }

    fn pair(model: Option<&str>, configuration: &str) -> DefaultPair {
        DefaultPair {
            harness: "claude-code".into(),
            model: model.map(Into::into),
            configuration_id: configuration.into(),
        }
    }

    fn tab_start(dir: &Path, asked: Option<DefaultPair>) -> Result<TabStart, SelectionError> {
        Project::read(dir, "acme")
            .unwrap()
            .tab_start(asked.map(ConversationPair::from).as_ref())
    }

    fn env_of(start: &TabStart) -> Vec<String> {
        start
            .switch
            .as_ref()
            .map(|switch| switch.env.exec_argv())
            .unwrap_or_default()
    }

    #[test]
    fn a_tab_starts_on_the_pair_it_asks_for_with_its_own_environment() {
        let dir = tempfile::tempdir().unwrap();
        migrated_project(dir.path());
        let asked = pair(Some("vendor/x"), "openrouter");

        let start = tab_start(dir.path(), Some(asked.clone())).unwrap();

        assert_eq!(start.conversation, Some(asked.into()));
        assert!(env_of(&start).contains(&"ANTHROPIC_MODEL=openrouter/vendor/x".to_string()));
    }

    #[test]
    fn a_conversation_starts_on_any_model_an_account_runs_and_keeps_its_name() {
        let dir = tempfile::tempdir().unwrap();
        migrated_project(dir.path());

        for model in ["default", "opusplan", "claude-unlisted-9[1m]"] {
            let asked = pair(Some(model), "anthropic");

            let start = tab_start(dir.path(), Some(asked.clone())).unwrap();

            assert_eq!(start.conversation, Some(asked.into()), "{model}");
        }
    }

    #[test]
    fn a_tab_without_a_pick_starts_on_the_default_pair_of_the_moment() {
        let dir = tempfile::tempdir().unwrap();
        migrated_project(dir.path());

        let first = tab_start(dir.path(), None).unwrap();
        set_default_selection_in(dir.path(), "acme", "claude-code", "vendor/x").unwrap();
        let second = tab_start(dir.path(), None).unwrap();

        assert_eq!(first.conversation, Some(pair(None, "anthropic").into()));
        assert!(first.switch.is_none());
        assert_eq!(
            second.conversation,
            Some(pair(Some("vendor/x"), "openrouter").into())
        );
        assert!(
            env_of(&second).contains(&"ANTHROPIC_MODEL=openrouter/vendor/x".to_string()),
            "the container was not rendered for the new default"
        );
    }

    #[test]
    fn a_tab_runs_a_discovered_model_of_the_default_configuration_in_its_own_environment() {
        let dir = tempfile::tempdir().unwrap();
        migrated_project(dir.path());
        set_default_selection_in(dir.path(), "acme", "claude-code", "vendor/x").unwrap();

        let start = tab_start(
            dir.path(),
            Some(pair(Some("vendor/discovered"), "openrouter")),
        )
        .unwrap();

        assert!(
            env_of(&start).contains(&"ANTHROPIC_MODEL=openrouter/vendor/discovered".to_string())
        );
        assert_eq!(
            default_pair_in(dir.path(), "acme").unwrap(),
            Some(pair(Some("vendor/x"), "openrouter"))
        );
    }

    #[test]
    fn a_pair_the_project_does_not_have_starts_no_tab() {
        let dir = tempfile::tempdir().unwrap();
        migrated_project(dir.path());
        let other_harness = DefaultPair {
            harness: "codex".into(),
            ..pair(Some("vendor/x"), "openrouter")
        };

        for asked in [
            pair(Some("vendor/x"), "anthropic"),
            pair(Some("vendor/x"), "gone"),
            other_harness,
        ] {
            assert!(matches!(
                tab_start(dir.path(), Some(asked)),
                Err(SelectionError::NotAvailable)
            ));
        }
    }

    #[test]
    fn a_tab_of_a_project_without_a_default_pair_starts_claude_code() {
        let dir = tempfile::tempdir().unwrap();
        registered_project(dir.path());

        let start = tab_start(dir.path(), None).unwrap();

        assert_eq!(start.plugin.manifest().slug, "claude-code");
        assert_eq!(start.conversation, None);
        assert!(start.switch.is_none());
    }

    #[test]
    fn a_tab_on_a_pair_the_stack_cannot_serve_is_refused_with_the_reason() {
        let dir = tempfile::tempdir().unwrap();
        migrated_project(dir.path());
        settings::update_in(dir.path(), "acme", |s| {
            let mut view = s.llm_view().unwrap();
            view.proxy_enabled = Some(false);
            s.set_llm_view(&view);
        })
        .unwrap();

        let refused = tab_start(dir.path(), Some(pair(Some("vendor/x"), "openrouter")));

        assert!(refused
            .map(|_| ())
            .unwrap_err()
            .to_string()
            .contains("only on the default configuration"));
    }

    const GATEWAY: &str =
        r#"{"limits": {"llm_egress": {"anthropic_base_url": "https://gw.example/a"}}}"#;

    fn under_policy<'a>(dir: &'a Path, policy: &str) -> Project<'a> {
        Project::of(dir, "acme", layers_under_policy(dir, "acme", policy))
    }

    #[test]
    fn under_the_gateway_policy_the_picker_offers_only_anthropic_configurations() {
        let dir = tempfile::tempdir().unwrap();
        migrated_project(dir.path());

        let choices = under_policy(dir.path(), GATEWAY).harness_choices().unwrap();

        assert!(!choices[0].models.is_empty());
        assert!(choices[0]
            .models
            .iter()
            .all(|m| m.configuration_id == "anthropic"));
    }

    #[test]
    fn under_the_gateway_policy_only_anthropic_pairs_remain() {
        let dir = tempfile::tempdir().unwrap();
        migrated_project(dir.path());

        let listed = texts(&under_policy(dir.path(), GATEWAY).pairs());

        assert!(!listed.is_empty());
        assert!(
            listed.iter().all(|p| p.ends_with("/anthropic")),
            "{listed:?}"
        );
    }

    fn first_anthropic_model() -> &'static str {
        ANTHROPIC_MODELS[0].id
    }

    fn with_a_shared_model(dir: &Path) {
        migrated_project(dir);
        settings::update_in(dir, "acme", |s| {
            let mut view = s.llm_view().unwrap();
            view.providers
                .push(entry("local", LlmProviderKind::Local, Some("vendor/x")));
            s.set_llm_view(&view);
        })
        .unwrap();
    }

    fn started(dir: &Path, harness: Option<&str>, model: Option<&str>) -> InteractiveLaunch {
        interactive_launch_in(dir, "acme", harness, model).unwrap()
    }

    #[test]
    fn a_start_without_a_request_runs_claude_code_with_no_extra_flags() {
        let dir = tempfile::tempdir().unwrap();
        migrated_project(dir.path());

        let launch = started(dir.path(), None, None);

        assert_eq!(launch.plugin.manifest().slug, "claude-code");
        assert!(launch.flags.is_empty());
    }

    #[test]
    fn a_project_without_a_default_pair_still_starts_claude_code_without_a_request() {
        let dir = tempfile::tempdir().unwrap();
        registered_project(dir.path());

        let launch = started(dir.path(), None, None);

        assert_eq!(launch.plugin.manifest().slug, "claude-code");
        assert!(launch.flags.is_empty());
    }

    #[test]
    fn another_model_of_the_default_configuration_starts_once_through_the_model_flag() {
        let dir = tempfile::tempdir().unwrap();
        migrated_project(dir.path());

        let plain = started(dir.path(), None, Some(first_anthropic_model()));
        let named = started(
            dir.path(),
            Some("claude-code"),
            Some(&format!("{}@anthropic", first_anthropic_model())),
        );

        let expected = ["--model".to_string(), first_anthropic_model().to_string()];
        assert_eq!(plain.flags, expected);
        assert_eq!(named.flags, expected);
        assert_eq!(
            default_pair_in(dir.path(), "acme").unwrap().unwrap().model,
            None
        );
    }

    #[test]
    fn the_model_of_an_anthropic_default_pair_reaches_the_session_as_the_model_flag() {
        let dir = tempfile::tempdir().unwrap();
        migrated_project(dir.path());
        let first = first_anthropic_model();
        let pair = DefaultPair {
            harness: "claude-code".into(),
            model: Some(first.into()),
            configuration_id: "anthropic".into(),
        };
        set_default_pair_in(dir.path(), "acme", &pair).unwrap();
        let expected = ["--model".to_string(), first.to_string()];

        assert_eq!(started(dir.path(), None, None).flags, expected);
        assert_eq!(started(dir.path(), None, Some(first)).flags, expected);
        assert_eq!(
            started(dir.path(), Some("claude-code"), None).flags,
            expected
        );
    }

    #[test]
    fn a_routed_default_pair_adds_no_flag_for_the_model_the_stack_already_runs() {
        let dir = tempfile::tempdir().unwrap();
        migrated_project(dir.path());
        set_default_selection_in(dir.path(), "acme", "claude-code", "vendor/x").unwrap();

        assert!(started(dir.path(), None, None).flags.is_empty());
        assert!(started(dir.path(), None, Some("vendor/x")).flags.is_empty());
    }

    fn exec_argv(launch: &InteractiveLaunch, project_flags: &[String]) -> Vec<String> {
        let (runtime, handles) = crate::runtime::mock_runtime::MockRuntimeBuilder::new().build();
        launch
            .interactive(project_flags, &["--resume-flag".to_string()])
            .run(&runtime, "acme_claude")
            .unwrap();
        let calls = handles.exec_calls.lock().unwrap();
        calls[0].argv.clone()
    }

    #[test]
    fn a_model_of_another_configuration_starts_once_on_it_and_leaves_the_default_pair() {
        let dir = tempfile::tempdir().unwrap();
        migrated_project(dir.path());
        let before = default_pair_in(dir.path(), "acme").unwrap();
        let project_flags = vec!["--project-only".to_string()];

        let launch = started(dir.path(), None, Some("vendor/x@openrouter"));
        let argv = exec_argv(&launch, &project_flags);

        let command = argv
            .iter()
            .position(|arg| arg == "/usr/local/bin/claude")
            .unwrap();
        let env = &argv[2..command];
        for set in [
            "ANTHROPIC_BASE_URL=http://proxy:4000",
            "ANTHROPIC_MODEL=openrouter/vendor/x",
            "ANTHROPIC_AUTH_TOKEN=sk-no-key-required",
        ] {
            assert!(env.iter().any(|arg| arg == set), "{set} missing: {env:?}");
        }
        let cleared = env.iter().position(|arg| arg == "env").unwrap();
        assert!(env[cleared..].contains(&"ANTHROPIC_API_KEY".to_string()));
        let mut flags: Vec<String> = crate::defaults::DEFAULT_FLAGS
            .iter()
            .map(|flag| flag.to_string())
            .collect();
        flags.push("--resume-flag".to_string());
        assert_eq!(argv[command + 1..], flags);
        assert!(launch.flags.is_empty());
        assert_eq!(default_pair_in(dir.path(), "acme").unwrap(), before);
    }

    #[test]
    fn the_subscription_starts_once_from_a_routed_default_with_its_model_flag() {
        let dir = tempfile::tempdir().unwrap();
        migrated_project(dir.path());
        set_default_selection_in(dir.path(), "acme", "claude-code", "vendor/x").unwrap();
        let first = first_anthropic_model();

        let launch = started(dir.path(), None, Some(&format!("{first}@anthropic")));
        let argv = exec_argv(&launch, &[]);

        assert_eq!(launch.flags, ["--model".to_string(), first.to_string()]);
        let cleared = argv.iter().position(|arg| arg == "env").unwrap();
        for key in ["ANTHROPIC_AUTH_TOKEN", "ANTHROPIC_MODEL"] {
            assert!(argv[cleared..].contains(&key.to_string()), "{argv:?}");
        }
        assert!(argv[..cleared]
            .iter()
            .all(|arg| !arg.starts_with("ANTHROPIC_AUTH_TOKEN=")));
        assert_eq!(
            default_pair_in(dir.path(), "acme")
                .unwrap()
                .unwrap()
                .configuration_id,
            "openrouter"
        );
    }

    #[test]
    fn a_start_on_the_default_configuration_keeps_the_project_flags_and_sets_no_environment() {
        let dir = tempfile::tempdir().unwrap();
        migrated_project(dir.path());
        let project_flags = vec!["--project-only".to_string()];

        let argv = exec_argv(&started(dir.path(), None, None), &project_flags);

        assert_eq!(
            argv[2..],
            ["/usr/local/bin/claude", "--project-only", "--resume-flag"]
        );
    }

    #[test]
    fn a_terminal_session_follows_a_default_the_running_container_was_not_rendered_for() {
        let dir = tempfile::tempdir().unwrap();
        migrated_project(dir.path());
        let rendered = crate::compose::compose_output_path_in(dir.path(), "acme").unwrap();
        std::fs::create_dir_all(rendered.parent().unwrap()).unwrap();
        std::fs::write(
            &rendered,
            "services:\n  claude:\n    environment:\n      - ANTHROPIC_CUSTOM_MODEL_OPTION=openrouter/vendor/x\n",
        )
        .unwrap();

        let on_the_subscription = exec_argv(&started(dir.path(), None, None), &[]);
        set_default_selection_in(dir.path(), "acme", "claude-code", "vendor/x").unwrap();
        let on_the_rendered_model = exec_argv(&started(dir.path(), None, None), &[]);

        let cleared = ["-u".to_string(), "ANTHROPIC_MODEL".to_string()];
        assert!(
            on_the_subscription.windows(2).any(|pair| pair == cleared),
            "{on_the_subscription:?}"
        );
        assert_eq!(
            on_the_rendered_model[2..],
            ["/usr/local/bin/claude", "--resume-flag"]
        );
    }

    #[test]
    fn an_anthropic_api_key_does_not_start_once_beside_a_subscription_default() {
        let dir = tempfile::tempdir().unwrap();
        migrated_project(dir.path());
        with_an_anthropic_key(dir.path());
        let model = format!("{}@anthropic-key", first_anthropic_model());

        let error = interactive_launch_in(dir.path(), "acme", None, Some(&model))
            .map(|_| ())
            .unwrap_err();

        assert!(
            matches!(&error, SelectionError::NotServed { configuration, .. } if configuration == "anthropic-key"),
            "{error:?}"
        );
        assert!(error.to_string().contains("share one proxy route"));
    }

    fn with_an_anthropic_key(dir: &Path) {
        settings::update_in(dir, "acme", |s| {
            let mut view = s.llm_view().unwrap();
            view.providers.push(entry(
                "anthropic-key",
                LlmProviderKind::AnthropicApiKey,
                None,
            ));
            s.set_llm_view(&view);
        })
        .unwrap();
    }

    const PINNED_CONFIGURATION: &str = r#"{"projects": {"llm": {"default": {
        "harness": "claude-code", "configuration_id": "anthropic"}}}}"#;

    fn pinning(model: &str, configuration: &str) -> String {
        serde_json::json!({"projects": {"llm": {"default": {
            "harness": "claude-code", "model": model, "configuration_id": configuration}}}})
        .to_string()
    }

    fn refusal<T>(outcome: Result<T, SelectionError>) -> PinDeparture {
        match outcome.map(|_| ()) {
            Err(SelectionError::PinnedByPolicy(departure)) => departure,
            other => panic!("expected a refusal of the policy, got {other:?}"),
        }
    }

    #[test]
    fn a_one_off_start_off_the_pinned_configuration_is_refused_and_names_the_policy() {
        let dir = tempfile::tempdir().unwrap();
        migrated_project(dir.path());

        let refused = refusal(
            under_policy(dir.path(), PINNED_CONFIGURATION)
                .interactive_launch(None, Some("vendor/x")),
        );

        assert_eq!(refused, PinDeparture::Configuration("anthropic".into()));
    }

    #[test]
    fn a_pin_of_the_configuration_alone_lets_another_model_of_it_start_once() {
        let dir = tempfile::tempdir().unwrap();
        migrated_project(dir.path());
        let first = first_anthropic_model();

        let launch = under_policy(dir.path(), PINNED_CONFIGURATION)
            .interactive_launch(None, Some(first))
            .unwrap_or_else(|e| panic!("{e}"));

        assert_eq!(launch.flags, ["--model".to_string(), first.to_string()]);
    }

    #[test]
    fn a_pin_of_the_whole_pair_refuses_another_model_of_the_pinned_configuration() {
        let dir = tempfile::tempdir().unwrap();
        migrated_project(dir.path());
        let first = first_anthropic_model();
        let project = under_policy(dir.path(), &pinning(first, "anthropic"));

        let one_off = project.interactive_launch(None, Some(ANTHROPIC_MODELS[1].id));
        let of_a_tab =
            project.launch_selection(&pair(Some(ANTHROPIC_MODELS[1].id), "anthropic").into());

        assert_eq!(refusal(one_off), PinDeparture::Model(first.into()));
        assert_eq!(refusal(of_a_tab), PinDeparture::Model(first.into()));
    }

    #[test]
    fn a_start_without_a_request_or_with_the_default_alias_runs_the_pinned_model() {
        let dir = tempfile::tempdir().unwrap();
        migrated_project(dir.path());
        let one_million = format!("{}[1m]", first_anthropic_model());
        let project = under_policy(dir.path(), &pinning(&one_million, "anthropic"));

        for model in [None, Some("default")] {
            let launch = project
                .interactive_launch(None, model)
                .unwrap_or_else(|e| panic!("{e}"));

            assert_eq!(launch.flags, ["--model".to_string(), one_million.clone()]);
        }
        for model in [None, Some("default")] {
            assert_eq!(
                project
                    .launch_selection(&pair(model, "anthropic").into())
                    .ok(),
                Some(pair(Some(&one_million), "anthropic").into())
            );
        }
    }

    #[test]
    fn a_pinned_model_the_project_cannot_start_refuses_every_start_and_every_choice() {
        let dir = tempfile::tempdir().unwrap();
        migrated_project(dir.path());

        for (model, configuration) in [("opus", "anthropic"), ("vendor/other", "openrouter")] {
            let project = under_policy(dir.path(), &pinning(model, configuration));
            let expected = PinDeparture::ModelNotStartable(model.into());

            assert_eq!(refusal(project.interactive_launch(None, None)), expected);
            assert_eq!(
                refusal(project.interactive_launch(None, Some("vendor/x"))),
                expected
            );
            assert_eq!(refusal(project.tab_start(None)), expected);
            assert_eq!(
                refusal(project.tab_start(Some(&pair(Some(model), configuration).into()))),
                expected
            );
            let choices = project.harness_choices().unwrap();
            assert!(choices[0].models.iter().all(|m| {
                m.unavailable
                    == Some(ModelUnavailable {
                        reason: expected.to_string(),
                        by_policy: true,
                    })
            }));
        }
    }

    #[test]
    fn a_pinned_configuration_the_project_does_not_have_refuses_the_start_without_a_request() {
        let dir = tempfile::tempdir().unwrap();
        migrated_project(dir.path());
        let project = under_policy(
            dir.path(),
            r#"{"projects": {"llm": {"default": {
                "harness": "codex", "configuration_id": "openrouter"}}}}"#,
        );

        assert_eq!(
            refusal(project.interactive_launch(None, None)),
            PinDeparture::NoPinnedPair
        );
    }

    #[test]
    fn a_tab_pair_is_permitted_only_within_the_pinned_part() {
        let dir = tempfile::tempdir().unwrap();
        migrated_project(dir.path());
        let within = ConversationPair::from(pair(Some(first_anthropic_model()), "anthropic"));
        let outside = ConversationPair::from(pair(Some("vendor/x"), "openrouter"));
        let project = under_policy(dir.path(), PINNED_CONFIGURATION);

        assert_eq!(project.launch_selection(&within).ok(), Some(within));
        assert_eq!(
            refusal(project.launch_selection(&outside)),
            PinDeparture::Configuration("anthropic".into())
        );
        assert_eq!(
            Project::read(dir.path(), "acme")
                .unwrap()
                .launch_selection(&outside)
                .ok(),
            Some(outside)
        );
    }

    fn reasons(choices: &[HarnessChoice], configuration: &str) -> Vec<Option<ModelUnavailable>> {
        choices[0]
            .models
            .iter()
            .filter(|m| m.configuration_id == configuration)
            .map(|m| m.unavailable.clone())
            .collect()
    }

    #[test]
    fn the_picker_marks_the_pairs_off_the_pin_as_set_by_the_policy_with_the_refusal_text() {
        let dir = tempfile::tempdir().unwrap();
        migrated_project(dir.path());

        let choices = under_policy(dir.path(), PINNED_CONFIGURATION)
            .harness_choices()
            .unwrap();

        assert!(reasons(&choices, "anthropic").iter().all(Option::is_none));
        assert_eq!(
            reasons(&choices, "openrouter"),
            [Some(ModelUnavailable {
                reason: "the policy of your organization sets the LLM configuration of this project to 'anthropic', so a session cannot start on another one".into(),
                by_policy: true,
            })]
        );
    }

    fn save_model(dir: &Path, model: &str) {
        let config = crate::claude_home::claude_config_dir(dir, "acme");
        std::fs::create_dir_all(&config).unwrap();
        std::fs::write(
            config.join("settings.json"),
            format!(r#"{{"model":"{model}"}}"#),
        )
        .unwrap();
    }

    fn account_default(choices: &[HarnessChoice]) -> &speedwave_llm_config::ModelChoice {
        choices[0]
            .models
            .iter()
            .find(|choice| choice.model.is_none())
            .unwrap()
    }

    #[test]
    fn the_account_default_names_the_saved_model_until_it_is_made_the_default() {
        let dir = tempfile::tempdir().unwrap();
        migrated_project(dir.path());
        save_model(dir.path(), "fable");

        let before = harness_choices_in(dir.path(), "acme").unwrap();
        set_default_selection_in(dir.path(), "acme", "claude-code", "vendor/x").unwrap();
        let kept = harness_choices_in(dir.path(), "acme").unwrap();
        set_default_pair_in(dir.path(), "acme", &pair(None, "anthropic")).unwrap();
        let after = harness_choices_in(dir.path(), "acme").unwrap();

        for choices in [&before, &kept] {
            assert_eq!(
                account_default(choices).saved_model.as_deref(),
                Some("claude-fable-5-2")
            );
        }
        assert_eq!(account_default(&after).saved_model, None);
        assert_eq!(
            default_pair_in(dir.path(), "acme").unwrap(),
            Some(pair(None, "anthropic"))
        );
    }

    #[test]
    fn a_saved_model_claude_code_does_not_take_is_no_saved_model() {
        let dir = tempfile::tempdir().unwrap();
        for foreign in ["llama3.3", "default", ""] {
            save_model(dir.path(), foreign);
            assert_eq!(saved_model_in(dir.path(), "acme"), None, "{foreign:?}");
        }
    }

    #[test]
    fn the_account_default_cannot_be_picked_under_a_pinned_model() {
        let dir = tempfile::tempdir().unwrap();
        migrated_project(dir.path());

        let choices = under_policy(dir.path(), &pinning(ANTHROPIC_MODELS[1].id, "anthropic"))
            .harness_choices()
            .unwrap();

        assert!(account_default(&choices)
            .unavailable
            .as_ref()
            .is_some_and(|why| why.by_policy));
    }

    #[test]
    fn the_picker_marks_a_pair_the_stack_cannot_serve_with_the_text_of_the_refused_start() {
        let dir = tempfile::tempdir().unwrap();
        migrated_project(dir.path());
        with_an_anthropic_key(dir.path());
        let model = format!("{}@anthropic-key", first_anthropic_model());

        let choices = harness_choices_in(dir.path(), "acme").unwrap();
        let refused_start = interactive_launch_in(dir.path(), "acme", None, Some(&model))
            .map(|_| ())
            .unwrap_err()
            .to_string();

        let key_models = reasons(&choices, "anthropic-key");
        assert!(!key_models.is_empty());
        assert!(key_models.iter().all(|unavailable| {
            unavailable.as_ref()
                == Some(&ModelUnavailable {
                    reason: refused_start.clone(),
                    by_policy: false,
                })
        }));
        assert!(reasons(&choices, "anthropic").iter().all(Option::is_none));
        assert!(reasons(&choices, "openrouter").iter().all(Option::is_none));
    }

    #[test]
    fn with_the_proxy_off_the_picker_leaves_only_the_default_configuration_available() {
        let dir = tempfile::tempdir().unwrap();
        migrated_project(dir.path());
        settings::update_in(dir.path(), "acme", |s| {
            let mut view = s.llm_view().unwrap();
            view.proxy_enabled = Some(false);
            s.set_llm_view(&view);
        })
        .unwrap();

        let choices = harness_choices_in(dir.path(), "acme").unwrap();

        assert!(reasons(&choices, "anthropic").iter().all(Option::is_none));
        assert_eq!(
            reasons(&choices, "openrouter"),
            [Some(ModelUnavailable {
                reason: "the LLM proxy is turned off for this project, so a session starts only on the default configuration and the model stored in it".into(),
                by_policy: false,
            })]
        );
    }

    #[test]
    fn a_model_in_two_configurations_is_ambiguous_without_the_configuration() {
        let dir = tempfile::tempdir().unwrap();
        with_a_shared_model(dir.path());

        let error = interactive_launch_in(dir.path(), "acme", None, Some("vendor/x"))
            .map(|_| ())
            .unwrap_err();

        let text = error.to_string();
        assert!(matches!(
            error,
            SelectionError::Resolve(ResolveError::Ambiguous { .. })
        ));
        assert!(text.contains("vendor/x@openrouter"), "{text}");
        assert!(text.contains("vendor/x@local"), "{text}");
    }

    #[test]
    fn a_model_without_a_default_pair_has_no_harness_to_start() {
        let dir = tempfile::tempdir().unwrap();
        registered_project(dir.path());

        let error = interactive_launch_in(dir.path(), "acme", None, Some("any"))
            .map(|_| ())
            .unwrap_err();

        assert!(matches!(error, SelectionError::NoDefault), "{error:?}");
    }

    #[test]
    fn an_unknown_model_or_harness_is_refused_with_its_reason() {
        let dir = tempfile::tempdir().unwrap();
        migrated_project(dir.path());

        let model = interactive_launch_in(dir.path(), "acme", None, Some("nothing")).map(|_| ());
        let harness = interactive_launch_in(dir.path(), "acme", Some("codex"), None).map(|_| ());

        assert!(matches!(
            model,
            Err(SelectionError::Resolve(ResolveError::UnknownModel { .. }))
        ));
        assert!(matches!(
            harness,
            Err(SelectionError::HarnessCannotStart(slug)) if slug == "codex"
        ));
    }

    #[test]
    fn the_default_choice_names_the_configuration_of_the_default_pair() {
        let dir = tempfile::tempdir().unwrap();
        migrated_project(dir.path());

        let choice = default_choice_in(dir.path(), "acme").unwrap().unwrap();

        assert_eq!(choice.harness, "claude-code");
        assert_eq!(choice.configuration_id, "anthropic");
        assert_eq!(choice.configuration_name, "Anthropic subscription");
        assert_eq!(choice.model, None);
    }

    #[test]
    fn the_default_choice_keeps_the_model_the_default_pins() {
        let dir = tempfile::tempdir().unwrap();
        migrated_project(dir.path());
        let first = first_anthropic_model();
        set_default_selection_in(dir.path(), "acme", "claude-code", first).unwrap();

        let choice = default_choice_in(dir.path(), "acme").unwrap().unwrap();

        assert_eq!(choice.model.as_deref(), Some(first));
    }

    #[test]
    fn a_project_without_configurations_has_no_default_choice() {
        let dir = tempfile::tempdir().unwrap();
        registered_project(dir.path());

        assert_eq!(default_choice_in(dir.path(), "acme").unwrap(), None);
    }

    #[test]
    fn the_default_is_set_from_a_harness_and_a_model_with_or_without_the_configuration() {
        let dir = tempfile::tempdir().unwrap();
        migrated_project(dir.path());

        let routed =
            set_default_selection_in(dir.path(), "acme", "claude-code", "vendor/x").unwrap();
        let native = set_default_selection_in(
            dir.path(),
            "acme",
            "claude-code",
            &format!("{}@anthropic", first_anthropic_model()),
        )
        .unwrap();

        assert_eq!(routed.configuration_id, "openrouter");
        assert_eq!(native.configuration_id, "anthropic");
        let stored = default_pair_in(dir.path(), "acme").unwrap().unwrap();
        assert_eq!(stored.configuration_id, "anthropic");
        assert_eq!(stored.model.as_deref(), Some(first_anthropic_model()));
    }

    #[test]
    fn an_ambiguous_or_unknown_default_changes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        with_a_shared_model(dir.path());
        let before = default_pair_in(dir.path(), "acme").unwrap();

        let ambiguous = set_default_selection_in(dir.path(), "acme", "claude-code", "vendor/x");
        let unknown = set_default_selection_in(dir.path(), "acme", "claude-code", "nothing");

        assert!(matches!(
            ambiguous,
            Err(SelectionError::Resolve(ResolveError::Ambiguous { .. }))
        ));
        assert!(unknown.is_err());
        assert_eq!(default_pair_in(dir.path(), "acme").unwrap(), before);
    }
}

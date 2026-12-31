use crate::defaults::ANTHROPIC_MODELS;
use crate::feature_flags::Feature;
use crate::harness::HarnessPlugin;
use crate::settings::{self, LlmSettings, ProjectSettings};
use speedwave_llm_config::{
    Configuration, DefaultPair, EnabledHarnesses, HarnessChoice, Pair, Pairs, ResolveError,
};
use std::path::Path;

const CLAUDE_CODE_SLUG: &str = "claude-code";

const NOT_AVAILABLE: &str =
    "this harness, model and configuration cannot be started in the project";

const MODEL_FLAG: &str = "--model";

/// Why a pair cannot be listed, resolved or stored.
#[derive(Debug)]
pub enum SelectionError {
    /// The request names no single pair.
    Resolve(ResolveError),
    /// The pair is not one the project can start.
    NotAvailable,
    /// The request needs a default pair and the project has none.
    NoDefault,
    /// The project does not run on the configuration.
    NotApplied {
        /// Id of the configuration asked for.
        configuration: String,
    },
    /// The settings cannot be read or written.
    Settings(String),
}

impl std::fmt::Display for SelectionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Resolve(error) => write!(f, "{error}"),
            Self::NotAvailable => f.write_str(NOT_AVAILABLE),
            Self::NoDefault => {
                f.write_str("the project has no default pair that can be started")
            }
            Self::NotApplied { configuration } => write!(
                f,
                "the configuration '{configuration}' is not the one the project runs on; a session starts only on the configuration of the default pair"
            ),
            Self::Settings(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for SelectionError {}

/// Every pair the project can start, after the experimental flag and the organization policy.
pub fn available_pairs(project: &str) -> Result<Pairs, SelectionError> {
    available_pairs_in(crate::consts::data_dir(), project)
}

fn available_pairs_in(data_dir: &Path, project: &str) -> Result<Pairs, SelectionError> {
    let settings = restricted_settings_in(data_dir, project)?;
    Ok(pairs_for(&settings, experimental_enabled_in(data_dir)?))
}

/// The default pair of the project, when the project has one that can still be started.
pub fn default_pair(project: &str) -> Result<Option<DefaultPair>, SelectionError> {
    default_pair_in(crate::consts::data_dir(), project)
}

fn default_pair_in(data_dir: &Path, project: &str) -> Result<Option<DefaultPair>, SelectionError> {
    let pairs = available_pairs_in(data_dir, project)?;
    let settings = restricted_settings_in(data_dir, project)?;
    let stored = settings.llm.as_ref().and_then(LlmSettings::default_pair);
    Ok(stored.filter(|pair| pairs.contains(pair)).cloned())
}

/// Stores the default pair of the project. The pair must be one the project can start.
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
    settings::update_in(data_dir, project, |settings| {
        if let Some(section) = settings.llm.as_mut() {
            section.set_default_pair(pair.clone());
        }
    })
    .map_err(|e| SelectionError::Settings(e.to_string()))?;
    Ok(())
}

/// The harnesses the pickers list, each with its models or the reason it cannot start.
pub fn harness_choices(project: &str) -> Result<Vec<HarnessChoice>, SelectionError> {
    harness_choices_in(crate::consts::data_dir(), project)
}

fn harness_choices_in(
    data_dir: &Path,
    project: &str,
) -> Result<Vec<HarnessChoice>, SelectionError> {
    let settings = restricted_settings_in(data_dir, project)?;
    Ok(choices_for(&settings, experimental_enabled_in(data_dir)?))
}

/// The pair the project can start that a harness, a model and a configuration name.
pub fn launch_selection(
    project: &str,
    harness: &str,
    model: Option<&str>,
    configuration_id: &str,
) -> Result<DefaultPair, SelectionError> {
    launch_selection_in(
        crate::consts::data_dir(),
        project,
        harness,
        model,
        configuration_id,
    )
}

fn launch_selection_in(
    data_dir: &Path,
    project: &str,
    harness: &str,
    model: Option<&str>,
    configuration_id: &str,
) -> Result<DefaultPair, SelectionError> {
    let selection = DefaultPair {
        harness: harness.to_string(),
        model: model.map(str::to_string),
        configuration_id: configuration_id.to_string(),
    };
    if available_pairs_in(data_dir, project)?.contains(&selection) {
        Ok(selection)
    } else {
        Err(SelectionError::NotAvailable)
    }
}

/// The harness plugin and the flags of an interactive session.
pub struct InteractiveLaunch {
    /// The harness plugin.
    pub plugin: &'static HarnessPlugin,
    /// Flags that select the model.
    pub flags: Vec<String>,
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
    let default = default_pair_in(data_dir, project)?;
    let selection = match (harness, model) {
        (None, None) => default.clone(),
        _ => Some(requested_selection_in(
            data_dir,
            project,
            default.as_ref(),
            harness,
            model,
        )?),
    };
    let configurations = configurations_of(&restricted_settings_in(data_dir, project)?);
    launch_of(selection, default.as_ref(), &configurations)
}

/// The listed pair the default names.
pub fn default_choice(project: &str) -> Result<Option<Pair>, SelectionError> {
    default_choice_in(crate::consts::data_dir(), project)
}

fn default_choice_in(data_dir: &Path, project: &str) -> Result<Option<Pair>, SelectionError> {
    let pairs = available_pairs_in(data_dir, project)?;
    let default = default_pair_in(data_dir, project)?;
    Ok(default.and_then(|pair| {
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
    set_default_pair_in(data_dir, project, &selection)?;
    Ok(selection)
}

fn resolve_selection_in(
    data_dir: &Path,
    project: &str,
    harness: &str,
    model: &str,
) -> Result<DefaultPair, SelectionError> {
    let pairs = available_pairs_in(data_dir, project)?;
    let experimental = experimental_enabled_in(data_dir)?;
    pairs
        .resolve(harness, model)
        .map(Pair::to_default)
        .map_err(|error| refusal_of(error, experimental))
}

fn requested_selection_in(
    data_dir: &Path,
    project: &str,
    default: Option<&DefaultPair>,
    harness: Option<&str>,
    model: Option<&str>,
) -> Result<DefaultPair, SelectionError> {
    let pairs = available_pairs_in(data_dir, project)?;
    let experimental = experimental_enabled_in(data_dir)?;
    let harness = harness
        .or(default.map(|pair| pair.harness.as_str()))
        .ok_or(SelectionError::NoDefault)?;
    let found = match (model, default) {
        (Some(model), _) => pairs.resolve(harness, model).map(Pair::to_default),
        (None, Some(default)) if default.harness == harness => Ok(default.clone()),
        (None, _) => pairs.first_of(harness).map(Pair::to_default),
    };
    found.map_err(|error| refusal_of(error, experimental))
}

fn refusal_of(error: ResolveError, experimental: bool) -> SelectionError {
    SelectionError::Resolve(
        error.naming_the_flag(&crate::harness::registered_descriptions(), experimental),
    )
}

fn launch_of(
    selection: Option<DefaultPair>,
    default: Option<&DefaultPair>,
    configurations: &[Configuration],
) -> Result<InteractiveLaunch, SelectionError> {
    match selection {
        None => Ok(InteractiveLaunch {
            plugin: crate::harness::claude_code(),
            flags: Vec::new(),
        }),
        Some(selection) => {
            let applied = default
                .filter(|pair| pair.configuration_id == selection.configuration_id)
                .ok_or_else(|| SelectionError::NotApplied {
                    configuration: selection.configuration_id.clone(),
                })?;
            let plugin = crate::harness::registered_plugin(&selection.harness)
                .ok_or(SelectionError::NotAvailable)?;
            let kind = configurations
                .iter()
                .find(|c| c.id == selection.configuration_id)
                .map(|c| c.kind)
                .ok_or(SelectionError::NotAvailable)?;
            Ok(InteractiveLaunch {
                plugin,
                flags: model_flags(selection.model_to_pass(kind, applied)),
            })
        }
    }
}

fn model_flags(model: Option<&str>) -> Vec<String> {
    model
        .map(|model| vec![MODEL_FLAG.to_string(), model.to_string()])
        .unwrap_or_default()
}

fn restricted_settings_in(
    data_dir: &Path,
    project: &str,
) -> Result<ProjectSettings, SelectionError> {
    let mut settings = settings::load_in(data_dir, project)
        .map_err(|e| SelectionError::Settings(e.to_string()))?
        .settings;
    let limits =
        settings::limits_in(data_dir).map_err(|e| SelectionError::Settings(e.to_string()))?;
    crate::llm_policy::restrict_settings(&mut settings, &limits);
    Ok(settings)
}

fn experimental_enabled_in(data_dir: &Path) -> Result<bool, SelectionError> {
    Ok(settings::load_machine_in(data_dir)
        .map_err(|e| SelectionError::Settings(e.to_string()))?
        .settings
        .feature_enabled(Feature::ExperimentalHarnesses))
}

fn pairs_for(settings: &ProjectSettings, experimental: bool) -> Pairs {
    let descriptions = crate::harness::registered_descriptions();
    let enabled = EnabledHarnesses::of(&descriptions, experimental);
    Pairs::of(&enabled, &configurations_of(settings), models_of)
}

fn choices_for(settings: &ProjectSettings, experimental: bool) -> Vec<HarnessChoice> {
    let descriptions = crate::harness::registered_descriptions();
    let enabled = EnabledHarnesses::of(&descriptions, experimental);
    Pairs::of(&enabled, &configurations_of(settings), models_of).choices(&enabled)
}

pub(crate) fn configurations_of(settings: &ProjectSettings) -> Vec<Configuration> {
    match (&settings.llm, settings.llm_view()) {
        (Some(section), _) => section.configurations().to_vec(),
        (None, Some(view)) => LlmSettings::from_config(&view).configurations().to_vec(),
        (None, None) => Vec::new(),
    }
}

fn models_of(harness: &str, configuration: &Configuration) -> Vec<String> {
    if harness == CLAUDE_CODE_SLUG && configuration.kind.is_anthropic() {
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
    use crate::settings::Limits;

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

        assert!(matches!(
            error,
            SelectionError::Resolve(ResolveError::HarnessUnavailable(_))
        ));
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
            m.model.as_deref() == Some(first) && m.configuration_name == "Claude subscription"
        }));
    }

    #[test]
    fn a_project_without_configurations_gets_claude_code_as_unavailable_with_the_kinds_it_needs() {
        let dir = tempfile::tempdir().unwrap();
        registered_project(dir.path());

        let choices = harness_choices_in(dir.path(), "acme").unwrap();

        let unavailable = choices[0].unavailable.as_ref().unwrap();
        assert!(choices[0].models.is_empty());
        assert!(unavailable.reason.starts_with("needs Claude subscription"));
    }

    #[test]
    fn a_pair_the_picker_lists_becomes_a_launch_selection() {
        let dir = tempfile::tempdir().unwrap();
        migrated_project(dir.path());

        let selection = launch_selection_in(
            dir.path(),
            "acme",
            "claude-code",
            Some("vendor/x"),
            "openrouter",
        )
        .unwrap();

        assert_eq!(selection.harness, "claude-code");
        assert_eq!(selection.model.as_deref(), Some("vendor/x"));
        assert_eq!(selection.configuration_id, "openrouter");
    }

    #[test]
    fn a_pair_the_picker_does_not_list_is_no_launch_selection() {
        let dir = tempfile::tempdir().unwrap();
        migrated_project(dir.path());

        let wrong_configuration = launch_selection_in(
            dir.path(),
            "acme",
            "claude-code",
            Some("vendor/x"),
            "anthropic",
        );
        let other_harness =
            launch_selection_in(dir.path(), "acme", "codex", Some("vendor/x"), "openrouter");

        assert!(matches!(
            wrong_configuration,
            Err(SelectionError::NotAvailable)
        ));
        assert!(matches!(other_harness, Err(SelectionError::NotAvailable)));
    }

    #[test]
    fn under_the_gateway_policy_the_picker_offers_only_anthropic_configurations() {
        let dir = tempfile::tempdir().unwrap();
        migrated_project(dir.path());
        let mut stored = settings::load_in(dir.path(), "acme").unwrap().settings;
        let policy: Limits =
            serde_json::from_str(r#"{"llm_egress":{"anthropic_base_url":"https://gw.example/a"}}"#)
                .unwrap();

        crate::llm_policy::restrict_settings(&mut stored, &policy);
        let choices = choices_for(&stored, true);

        assert!(choices[0]
            .models
            .iter()
            .all(|m| m.configuration_id == "anthropic"));
    }

    #[test]
    fn under_the_gateway_policy_only_anthropic_pairs_remain() {
        let dir = tempfile::tempdir().unwrap();
        migrated_project(dir.path());
        let mut stored = settings::load_in(dir.path(), "acme").unwrap().settings;
        let policy: Limits =
            serde_json::from_str(r#"{"llm_egress":{"anthropic_base_url":"https://gw.example/a"}}"#)
                .unwrap();

        crate::llm_policy::restrict_settings(&mut stored, &policy);
        let listed = texts(&pairs_for(&stored, true));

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

    #[test]
    fn a_configuration_other_than_the_one_the_project_runs_on_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        migrated_project(dir.path());

        let error = interactive_launch_in(dir.path(), "acme", None, Some("vendor/x"))
            .map(|_| ())
            .unwrap_err();

        assert!(
            matches!(&error, SelectionError::NotApplied { configuration } if configuration == "openrouter"),
            "{error:?}"
        );
        assert!(error
            .to_string()
            .contains("only on the configuration of the default pair"));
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
            Err(SelectionError::Resolve(ResolveError::HarnessUnavailable(_)))
        ));
    }

    #[test]
    fn the_default_choice_names_the_configuration_of_the_default_pair() {
        let dir = tempfile::tempdir().unwrap();
        migrated_project(dir.path());

        let choice = default_choice_in(dir.path(), "acme").unwrap().unwrap();

        assert_eq!(choice.harness, "claude-code");
        assert_eq!(choice.configuration_id, "anthropic");
        assert_eq!(choice.configuration_name, "Claude subscription");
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

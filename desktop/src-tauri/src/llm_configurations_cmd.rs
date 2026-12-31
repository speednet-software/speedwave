use crate::chat::TabPair;
use crate::chat_registry::{SharedChatSessions, TabEntry};
use crate::chat_session_cmd::recorded_conversation;
use crate::llm_cmd::discovery::{
    discover_llm_models_with_fallback, DiscoverResult, OPENAI_PROVIDER,
};
use crate::types::check_project;
use serde::{Deserialize, Serialize};
use speedwave_runtime::api::llm_configurations::{
    self, ConfigurationEdit, ConfigurationError, ConfigurationList, ConfigurationView,
    CredentialChange, Kind, KindOption, NewConfiguration,
};
use speedwave_runtime::api::llm_selection::{
    self, ConversationPair, DefaultPair, HarnessChoice, LeftPair,
};

const MSG_TEST_UNSUPPORTED: &str =
    "a connection test exists only for a server you run, for OpenRouter and for an OpenAI key";
const MSG_TEST_WITHOUT_KEY: &str = "the configuration has no key to test";

#[derive(Serialize, Debug, Clone)]
pub(crate) struct LlmConfigurationChange {
    configuration: Option<ConfigurationView>,
    restage_error: Option<String>,
}

#[derive(Serialize, Debug, Clone, PartialEq)]
pub(crate) struct ChatPair {
    harness: String,
    model: Option<String>,
    configuration_id: String,
    context_tokens: Option<u32>,
    configuration: Option<ConfigurationView>,
}

#[derive(Serialize, Debug, Clone)]
pub(crate) struct StartedOn {
    #[serde(flatten)]
    pair: ChatPair,
    left: Option<LeftPair>,
}

#[derive(Serialize, Debug, Clone, PartialEq)]
#[serde(tag = "state", rename_all = "snake_case")]
pub(crate) enum TabPairAnswer {
    Running {
        session_id: Option<String>,
        #[serde(flatten)]
        pair: ChatPair,
    },
    Ended {
        session_id: String,
        #[serde(flatten)]
        pair: ChatPair,
    },
    NextNewChat {
        #[serde(flatten)]
        pair: ChatPair,
        saved_model: Option<String>,
    },
}

#[derive(Deserialize)]
pub(crate) struct NewLlmConfiguration {
    kind: Kind,
    name: Option<String>,
    base_url: Option<String>,
    model: Option<String>,
    context_tokens: Option<u32>,
    api_key: Option<String>,
    custom_headers: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct LlmConfigurationUpdate {
    name: Option<String>,
    base_url: Option<String>,
    model: Option<String>,
    context_tokens: Option<u32>,
    api_key: Option<String>,
    clear_api_key: bool,
    custom_headers: Option<String>,
    clear_custom_headers: bool,
}

#[tauri::command]
pub(crate) async fn list_llm_configurations(project: String) -> Result<ConfigurationList, String> {
    check_project(&project)?;
    blocking(move || llm_configurations::list_configurations(&project).map_err(text)).await
}

#[tauri::command]
pub(crate) async fn list_llm_kinds(project: String) -> Result<Vec<KindOption>, String> {
    check_project(&project)?;
    blocking(move || llm_configurations::offered_kinds(&project).map_err(text)).await
}

#[tauri::command]
pub(crate) async fn add_llm_configuration(
    project: String,
    configuration: NewLlmConfiguration,
) -> Result<LlmConfigurationChange, String> {
    check_project(&project)?;
    blocking(move || {
        let new = new_configuration(configuration)?;
        let view = llm_configurations::add_configuration(&project, new).map_err(text)?;
        Ok(changed(&project, Some(view)))
    })
    .await
}

#[tauri::command]
pub(crate) async fn update_llm_configuration(
    project: String,
    id: String,
    update: LlmConfigurationUpdate,
) -> Result<LlmConfigurationChange, String> {
    check_project(&project)?;
    blocking(move || {
        let edit = configuration_edit(update)?;
        let view = llm_configurations::edit_configuration(&project, &id, edit).map_err(text)?;
        Ok(changed(&project, Some(view)))
    })
    .await
}

#[tauri::command]
pub(crate) async fn remove_llm_configuration(
    project: String,
    id: String,
) -> Result<LlmConfigurationChange, String> {
    check_project(&project)?;
    blocking(move || {
        llm_configurations::remove_configuration(&project, &id).map_err(text)?;
        Ok(changed(&project, None))
    })
    .await
}

#[tauri::command]
pub(crate) async fn test_llm_configuration(
    project: String,
    id: String,
) -> Result<DiscoverResult, String> {
    check_project(&project)?;
    let (provider, base_url, key) = blocking({
        let project = project.clone();
        move || {
            let view = llm_configurations::configuration(&project, &id).map_err(text)?;
            let (provider, base_url) = probe_target(view.kind, view.base_url.as_deref())?;
            let key = probe_key(view.kind, || {
                llm_configurations::stored_key(&project, &id).map_err(text)
            })?;
            Ok((provider, base_url, key))
        }
    })
    .await?;
    discover_llm_models_with_fallback(provider, &base_url, key.as_deref(), None, Some(&project))
        .await
}

#[tauri::command]
pub(crate) async fn sign_out_of_llm_configuration(
    project: String,
    id: String,
) -> Result<(), String> {
    check_project(&project)?;
    blocking(move || {
        crate::auth_commands::invalidate_sign_in_verdict(&project);
        llm_configurations::sign_out_of_configuration(&project, &id).map_err(text)
    })
    .await
}

#[tauri::command]
pub(crate) async fn get_default_llm_pair(project: String) -> Result<Option<DefaultPair>, String> {
    check_project(&project)?;
    blocking(move || llm_selection::default_pair(&project).map_err(|e| e.to_string())).await
}

#[tauri::command]
pub(crate) async fn set_default_llm_pair(project: String, pair: DefaultPair) -> Result<(), String> {
    check_project(&project)?;
    blocking(move || llm_selection::set_default_pair(&project, &pair).map_err(|e| e.to_string()))
        .await
}

#[tauri::command]
pub(crate) async fn list_llm_pairs(project: String) -> Result<Vec<HarnessChoice>, String> {
    check_project(&project)?;
    blocking(move || llm_selection::harness_choices(&project).map_err(|e| e.to_string())).await
}

#[tauri::command]
pub(crate) async fn get_chat_pair(
    project: String,
    tab_id: String,
    session_id: Option<String>,
    state: tauri::State<'_, SharedChatSessions>,
) -> Result<Option<TabPairAnswer>, String> {
    check_project(&project)?;
    crate::chat_registry::validate_tab_id(&tab_id)?;
    let registry = state.inner().clone();
    blocking(move || {
        let entry = registry
            .entry(&tab_id)
            .filter(|entry| entry.project == project);
        let of_the_tab = entry.as_ref().and_then(TabEntry::tab_pair);
        let known = match (of_the_tab, session_id) {
            (Some(running @ TabPair::Running { .. }), _) => Some(running),
            (_, Some(session_id)) => recorded_conversation(&project, entry.as_ref(), &session_id)?
                .pair()
                .cloned()
                .map(|pair| TabPair::Ended { session_id, pair }),
            (ended, None) => ended,
        };
        match known {
            Some(known) => Ok(Some(TabPairAnswer::of(&project, known))),
            None => next_new_chat(&project),
        }
    })
    .await
}

impl StartedOn {
    pub(crate) fn of(project: &str, pair: &ConversationPair, left: Option<LeftPair>) -> Self {
        Self {
            pair: ChatPair::of(project, pair),
            left,
        }
    }
}

impl TabPairAnswer {
    fn of(project: &str, known: TabPair) -> Self {
        match known {
            TabPair::Running { session_id, pair } => Self::Running {
                session_id,
                pair: ChatPair::of(project, &pair),
            },
            TabPair::Ended { session_id, pair } => Self::Ended {
                session_id,
                pair: ChatPair::of(project, &pair),
            },
        }
    }
}

impl ChatPair {
    fn of(project: &str, pair: &ConversationPair) -> Self {
        Self {
            harness: pair.harness().to_string(),
            model: pair.model().map(str::to_string),
            configuration_id: pair.configuration_id().to_string(),
            context_tokens: pair.context_tokens(),
            configuration: described(project, pair.configuration_id()),
        }
    }

    fn of_the_default(project: &str, pair: DefaultPair) -> Self {
        Self {
            configuration: described(project, &pair.configuration_id),
            harness: pair.harness,
            model: pair.model,
            configuration_id: pair.configuration_id,
            context_tokens: None,
        }
    }
}

fn described(project: &str, configuration_id: &str) -> Option<ConfigurationView> {
    llm_configurations::configuration(project, configuration_id).ok()
}

fn next_new_chat(project: &str) -> Result<Option<TabPairAnswer>, String> {
    let default = llm_selection::default_pair(project).map_err(|e| e.to_string())?;
    Ok(default.map(|pair| TabPairAnswer::NextNewChat {
        saved_model: pair
            .model
            .is_none()
            .then(|| llm_selection::saved_model(project))
            .flatten(),
        pair: ChatPair::of_the_default(project, pair),
    }))
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|e| e.to_string())?
}

fn text(error: ConfigurationError) -> String {
    error.to_string()
}

fn new_configuration(new: NewLlmConfiguration) -> Result<NewConfiguration, String> {
    if let Some(url) = &new.base_url {
        crate::llm_cmd::validate_llm_base_url(url)?;
    }
    Ok(NewConfiguration {
        kind: new.kind,
        name: new.name,
        base_url: new.base_url,
        model: new.model,
        context_tokens: new.context_tokens,
        api_key: validated_key(new.api_key)?,
        custom_headers: validated_headers(new.custom_headers)?,
    })
}

fn validated_key(value: Option<String>) -> Result<Option<String>, String> {
    value
        .filter(|v| !v.trim().is_empty())
        .map(|v| crate::containers_cmd::validate_api_key(&v))
        .transpose()
}

fn validated_headers(value: Option<String>) -> Result<Option<String>, String> {
    value
        .filter(|v| !v.trim().is_empty())
        .map(|v| crate::containers_cmd::validate_custom_headers(&v))
        .transpose()
}

fn changed(project: &str, configuration: Option<ConfigurationView>) -> LlmConfigurationChange {
    LlmConfigurationChange {
        configuration,
        restage_error: crate::integrations_cmd::restage_container_secrets_now(project).err(),
    }
}

fn configuration_edit(update: LlmConfigurationUpdate) -> Result<ConfigurationEdit, String> {
    if let Some(url) = &update.base_url {
        crate::llm_cmd::validate_llm_base_url(url)?;
    }
    Ok(ConfigurationEdit {
        name: update.name,
        base_url: update.base_url,
        model: update.model,
        context_tokens: update.context_tokens,
        api_key: credential(validated_key(update.api_key)?, update.clear_api_key),
        custom_headers: credential(
            validated_headers(update.custom_headers)?,
            update.clear_custom_headers,
        ),
    })
}

fn credential(value: Option<String>, clear: bool) -> CredentialChange {
    match (value, clear) {
        (Some(value), _) => CredentialChange::Replace(value),
        (None, true) => CredentialChange::Remove,
        (None, false) => CredentialChange::Keep,
    }
}

fn probe_target(kind: Kind, base_url: Option<&str>) -> Result<(&'static str, String), String> {
    match kind {
        Kind::LocalServer => {
            let url = base_url.ok_or_else(|| "the server has no address".to_string())?;
            crate::llm_cmd::validate_llm_base_url(url)?;
            Ok(("local", url.to_string()))
        }
        Kind::OpenRouter => Ok(("openrouter", String::new())),
        Kind::OpenAiApiKey => Ok((OPENAI_PROVIDER, String::new())),
        _ => Err(MSG_TEST_UNSUPPORTED.to_string()),
    }
}

fn probe_key(
    kind: Kind,
    stored: impl FnOnce() -> Result<Option<String>, String>,
) -> Result<Option<String>, String> {
    if kind != Kind::OpenAiApiKey {
        return Ok(None);
    }
    stored()?
        .map(Some)
        .ok_or_else(|| MSG_TEST_WITHOUT_KEY.to_string())
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "test assertions may unwrap freely")]
mod tests {
    use super::*;

    fn chat_pair() -> ChatPair {
        ChatPair {
            harness: "claude-code".into(),
            model: Some("vendor/x".into()),
            configuration_id: "openrouter".into(),
            context_tokens: Some(8_192),
            configuration: None,
        }
    }

    fn wire(value: impl Serialize, extra: serde_json::Value) -> bool {
        let mut expected = serde_json::json!({
            "harness": "claude-code",
            "model": "vendor/x",
            "configuration_id": "openrouter",
            "context_tokens": 8192,
            "configuration": null,
        });
        for (key, value) in extra.as_object().unwrap() {
            expected[key] = value.clone();
        }
        serde_json::to_value(value).unwrap() == expected
    }

    #[test]
    fn the_answer_about_a_tab_says_which_question_it_answers() {
        assert!(wire(
            TabPairAnswer::Running {
                session_id: None,
                pair: chat_pair(),
            },
            serde_json::json!({"state": "running", "session_id": null})
        ));
        assert!(wire(
            TabPairAnswer::Ended {
                session_id: "s-1".into(),
                pair: chat_pair(),
            },
            serde_json::json!({"state": "ended", "session_id": "s-1"})
        ));
        assert!(wire(
            TabPairAnswer::NextNewChat {
                pair: chat_pair(),
                saved_model: Some("opus".into()),
            },
            serde_json::json!({"state": "next_new_chat", "saved_model": "opus"})
        ));
    }

    #[test]
    fn a_start_answers_the_pair_it_runs_on_and_why_it_left_the_one_asked_for() {
        let started = |left| StartedOn {
            pair: chat_pair(),
            left,
        };
        let reason = || "gone".to_string();

        assert!(wire(started(None), serde_json::json!({"left": null})));
        for (left, kind) in [
            (LeftPair::KeptEarlier { reason: reason() }, "kept_earlier"),
            (LeftPair::OnDefault { reason: reason() }, "on_default"),
        ] {
            assert!(wire(
                started(Some(left)),
                serde_json::json!({"left": {"kind": kind, "reason": "gone"}})
            ));
        }
        assert!(wire(
            started(Some(LeftPair::NeverRecorded)),
            serde_json::json!({"left": {"kind": "never_recorded"}})
        ));
    }

    #[test]
    fn a_connection_test_exists_for_a_local_server_with_an_address_and_for_openrouter() {
        assert_eq!(
            probe_target(Kind::LocalServer, Some("http://localhost:1234")),
            Ok(("local", "http://localhost:1234".to_string()))
        );
        assert_eq!(
            probe_target(Kind::OpenRouter, None),
            Ok(("openrouter", String::new()))
        );
    }

    #[test]
    fn a_connection_test_exists_for_an_openai_key() {
        assert_eq!(
            probe_target(Kind::OpenAiApiKey, None),
            Ok((OPENAI_PROVIDER, String::new()))
        );
    }

    #[test]
    fn a_connection_test_is_refused_without_an_address_and_for_other_kinds() {
        assert!(probe_target(Kind::LocalServer, None).is_err());
        for kind in [
            Kind::ChatgptSubscription,
            Kind::AnthropicSubscription,
            Kind::AnthropicApiKey,
        ] {
            assert_eq!(
                probe_target(kind, None),
                Err(MSG_TEST_UNSUPPORTED.to_string())
            );
        }
    }

    #[test]
    fn the_test_of_an_openai_key_sends_the_stored_key() {
        let key = probe_key(Kind::OpenAiApiKey, || Ok(Some("sk-stored".into())));

        assert_eq!(key, Ok(Some("sk-stored".to_string())));
    }

    #[test]
    fn the_test_of_an_openai_configuration_without_a_key_is_refused() {
        let key = probe_key(Kind::OpenAiApiKey, || Ok(None));

        assert_eq!(key, Err(MSG_TEST_WITHOUT_KEY.to_string()));
    }

    #[test]
    fn the_test_of_another_kind_never_reads_a_stored_key() {
        for kind in [Kind::LocalServer, Kind::OpenRouter] {
            let key = probe_key(kind, || Err("the key was read".into()));

            assert_eq!(key, Ok(None));
        }
    }

    #[test]
    fn a_blank_key_is_the_same_as_no_key() {
        assert_eq!(validated_key(Some("  ".into())).unwrap(), None);
        assert_eq!(validated_key(None).unwrap(), None);
    }

    #[test]
    fn a_key_with_a_newline_is_refused() {
        assert!(validated_key(Some("sk-a\nb".into())).is_err());
    }

    #[test]
    fn a_new_value_replaces_and_a_clear_removes_and_nothing_keeps() {
        assert!(matches!(
            credential(Some("v".into()), true),
            CredentialChange::Replace(_)
        ));
        assert!(matches!(credential(None, true), CredentialChange::Remove));
        assert!(matches!(credential(None, false), CredentialChange::Keep));
    }
}

use crate::chat_registry::SharedChatSessions;
use crate::llm_cmd::discovery::{
    discover_llm_models_with_fallback, DiscoverResult, OPENAI_PROVIDER,
};
use crate::types::check_project;
use serde::{Deserialize, Serialize};
use speedwave_runtime::api::llm_configurations::{
    self, ConfigurationEdit, ConfigurationError, ConfigurationList, ConfigurationView,
    CredentialChange, Kind, KindOption, NewConfiguration,
};
use speedwave_runtime::api::llm_selection::{self, DefaultPair, HarnessChoice};

const MSG_TEST_UNSUPPORTED: &str =
    "a connection test exists only for a server you run, for OpenRouter and for an OpenAI key";
const MSG_TEST_WITHOUT_KEY: &str = "the configuration has no key to test";

#[derive(Serialize, Debug, Clone)]
pub(crate) struct LlmConfigurationChange {
    configuration: Option<ConfigurationView>,
    restage_error: Option<String>,
}

#[derive(Serialize, Debug, Clone)]
pub(crate) struct ChatPair {
    harness: String,
    model: Option<String>,
    configuration_id: String,
    pinned: bool,
    configuration: Option<ConfigurationView>,
}

#[derive(Deserialize)]
pub(crate) struct ChatSelection {
    harness: String,
    model: Option<String>,
    configuration_id: String,
}

impl ChatSelection {
    pub(crate) fn resolve(&self, project: &str) -> Result<DefaultPair, String> {
        llm_selection::launch_selection(
            project,
            &self.harness,
            self.model.as_deref(),
            &self.configuration_id,
        )
        .map_err(|e| e.to_string())
    }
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
    state: tauri::State<'_, SharedChatSessions>,
) -> Result<Option<ChatPair>, String> {
    check_project(&project)?;
    crate::chat_registry::validate_tab_id(&tab_id)?;
    let registry = state.inner().clone();
    blocking(move || {
        let pinned = registry
            .entry(&tab_id)
            .and_then(|entry| entry.session.lock().ok()?.pinned_selection().cloned());
        let default = llm_selection::default_pair(&project).map_err(|e| e.to_string())?;
        Ok(pair_for_tab(pinned, default).map(|(pair, pinned)| {
            let configuration =
                llm_configurations::configuration(&project, &pair.configuration_id).ok();
            ChatPair {
                harness: pair.harness,
                model: pair.model,
                configuration_id: pair.configuration_id,
                pinned,
                configuration,
            }
        }))
    })
    .await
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

fn pair_for_tab(
    pinned: Option<DefaultPair>,
    default: Option<DefaultPair>,
) -> Option<(DefaultPair, bool)> {
    match pinned {
        Some(selection) => Some((selection, true)),
        None => default.map(|pair| (pair, false)),
    }
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "test assertions may unwrap freely")]
mod tests {
    use super::*;

    fn selection() -> DefaultPair {
        DefaultPair {
            harness: "claude-code".into(),
            model: Some("opus".into()),
            configuration_id: "anthropic".into(),
        }
    }

    fn default() -> DefaultPair {
        DefaultPair {
            harness: "claude-code".into(),
            model: None,
            configuration_id: "openrouter".into(),
        }
    }

    #[test]
    fn a_tab_with_a_pinned_selection_shows_it_instead_of_the_default() {
        let (pair, pinned) = pair_for_tab(Some(selection()), Some(default())).unwrap();

        assert!(pinned);
        assert_eq!(pair.configuration_id, "anthropic");
        assert_eq!(pair.model.as_deref(), Some("opus"));
    }

    #[test]
    fn a_new_tab_shows_the_default_pair() {
        let (pair, pinned) = pair_for_tab(None, Some(default())).unwrap();

        assert!(!pinned);
        assert_eq!(pair.configuration_id, "openrouter");
    }

    #[test]
    fn a_project_without_a_pair_shows_none() {
        assert!(pair_for_tab(None, None).is_none());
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

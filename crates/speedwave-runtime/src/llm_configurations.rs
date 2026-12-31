use crate::feature_flags::Feature;
use crate::llm_policy::MANAGED_LLM_ERROR;
use crate::settings::{self, Limits, LlmSettings, SettingsError};
use serde::Serialize;
use speedwave_llm_config::{
    validate, validate_complete, Configuration, Credential, EnabledHarnesses, HarnessDescription,
    Kind, KindGroup, ValidationError,
};
use speedwave_secret_store::{SecretName, SecretStore};
use std::path::Path;

const ALREADY_CONFIGURED: &str = "already configured";
const LOCAL_PROVIDER_ID: &str = "local";

/// A harness as a configuration lists it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct HarnessRef {
    /// Slug of the harness plugin.
    pub slug: String,
    /// The name the person sees.
    pub name: String,
}

/// Status of a configuration.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ConfigurationStatus {
    /// A subscription has credentials in the project.
    SignedIn,
    /// A subscription has no credentials in the project.
    NotSignedIn,
    /// A key is stored.
    KeyOk,
    /// A key is needed and none is stored.
    KeyMissing,
    /// An address is set.
    ServerConfigured,
    /// An address is needed and none is set.
    ServerMissing,
}

/// A configuration as the screen lists it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ConfigurationView {
    /// Unique slug of the configuration.
    pub id: String,
    /// What the configuration connects to.
    pub kind: Kind,
    /// The menu group.
    pub group: KindGroup,
    /// The name the person sees.
    pub name: String,
    /// Address of a server the person runs.
    pub base_url: Option<String>,
    /// The model the configuration routes.
    pub model: Option<String>,
    /// Context window of the model.
    pub context_tokens: Option<u32>,
    /// A key is stored.
    pub has_api_key: bool,
    /// Custom headers are stored.
    pub has_custom_headers: bool,
    /// Status of the configuration.
    pub status: ConfigurationStatus,
    /// The harnesses it works with.
    pub works_with: Vec<HarnessRef>,
    /// A harness can sign in to it.
    pub can_sign_in: bool,
}

/// The configurations of a project.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ConfigurationList {
    /// The configurations.
    pub configurations: Vec<ConfigurationView>,
    /// An organization policy hides configurations.
    pub managed_by_policy: bool,
}

/// A kind of configuration in the "add configuration" menu.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct KindOption {
    /// The kind.
    pub kind: Kind,
    /// The name of the kind.
    pub name: String,
    /// The menu group.
    pub group: KindGroup,
    /// The harnesses it works with.
    pub works_with: Vec<HarnessRef>,
    /// The kind can be added now.
    pub enabled: bool,
    /// Why the kind cannot be added now.
    pub disabled_reason: Option<String>,
}

/// What happens to a stored key or header.
pub enum CredentialChange {
    /// The stored value stays.
    Keep,
    /// The stored value is deleted.
    Remove,
    /// The stored value is replaced.
    Replace(String),
}

/// A new configuration.
pub struct NewConfiguration {
    /// What the configuration connects to.
    pub kind: Kind,
    /// The name the person sees.
    pub name: Option<String>,
    /// Address of a server the person runs.
    pub base_url: Option<String>,
    /// The model the configuration routes.
    pub model: Option<String>,
    /// Context window of the model.
    pub context_tokens: Option<u32>,
    /// The key to store.
    pub api_key: Option<String>,
    /// The custom headers to store.
    pub custom_headers: Option<String>,
}

/// What changes in a configuration.
pub struct ConfigurationEdit {
    /// A new name.
    pub name: Option<String>,
    /// A new address.
    pub base_url: Option<String>,
    /// A new model.
    pub model: Option<String>,
    /// A new context window.
    pub context_tokens: Option<u32>,
    /// What happens to the key.
    pub api_key: CredentialChange,
    /// What happens to the custom headers.
    pub custom_headers: CredentialChange,
}

/// Why a configuration cannot be listed, added, changed or removed.
#[derive(Debug)]
pub enum ConfigurationError {
    /// An organization policy hides the kind.
    ManagedByPolicy,
    /// No enabled harness accepts the kind.
    KindNotOffered(Kind),
    /// The project has no such configuration.
    Unknown(String),
    /// A value breaks a rule.
    Invalid(String),
    /// No harness signs in to the kind.
    NoHarnessPlugin(Kind),
    /// The settings or the secret store cannot be read or written.
    Storage(String),
}

impl std::fmt::Display for ConfigurationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::ManagedByPolicy => f.write_str(MANAGED_LLM_ERROR),
            Self::KindNotOffered(kind) => {
                write!(f, "no enabled harness works with {}", kind.default_name())
            }
            Self::Unknown(id) => write!(f, "the project has no configuration '{id}'"),
            Self::Invalid(message) | Self::Storage(message) => f.write_str(message),
            Self::NoHarnessPlugin(kind) => write!(
                f,
                "signing in to or out of {} needs the harness plugin that provides it, and none is installed",
                kind.default_name()
            ),
        }
    }
}

impl std::error::Error for ConfigurationError {}

struct Scope<'a> {
    data_dir: &'a Path,
    project: &'a str,
    limits: Limits,
    experimental: bool,
    descriptions: Vec<HarnessDescription>,
}

struct SecretWrite {
    credential: Credential,
    value: Option<String>,
}

/// The configurations of the project.
pub fn list_configurations(project: &str) -> Result<ConfigurationList, ConfigurationError> {
    Scope::load(crate::consts::data_dir(), project)?.list()
}

/// One configuration of the project.
pub fn configuration(project: &str, id: &str) -> Result<ConfigurationView, ConfigurationError> {
    Scope::load(crate::consts::data_dir(), project)?.find(id)
}

/// The key stored for a configuration.
pub fn stored_key(project: &str, id: &str) -> Result<Option<String>, ConfigurationError> {
    Scope::load(crate::consts::data_dir(), project)?.key(id)
}

/// The kinds the "add configuration" menu offers.
pub fn offered_kinds(project: &str) -> Result<Vec<KindOption>, ConfigurationError> {
    Scope::load(crate::consts::data_dir(), project)?.kinds()
}

/// Adds a configuration.
pub fn add_configuration(
    project: &str,
    new: NewConfiguration,
) -> Result<ConfigurationView, ConfigurationError> {
    Scope::load(crate::consts::data_dir(), project)?.add(new)
}

/// Changes a configuration.
pub fn edit_configuration(
    project: &str,
    id: &str,
    edit: ConfigurationEdit,
) -> Result<ConfigurationView, ConfigurationError> {
    Scope::load(crate::consts::data_dir(), project)?.edit(id, edit)
}

/// Removes a configuration.
pub fn remove_configuration(project: &str, id: &str) -> Result<(), ConfigurationError> {
    Scope::load(crate::consts::data_dir(), project)?.remove(id)
}

/// Adds the subscription a person signed in to, as the default of a project without one.
pub fn adopt_subscription(project: &str) -> Result<bool, ConfigurationError> {
    Scope::load(crate::consts::data_dir(), project)?.adopt_subscription()
}

/// Signs out of a subscription.
pub fn sign_out_of_configuration(project: &str, id: &str) -> Result<(), ConfigurationError> {
    Scope::load(crate::consts::data_dir(), project)?.sign_out(id)
}

impl<'a> Scope<'a> {
    fn load(data_dir: &'a Path, project: &'a str) -> Result<Self, ConfigurationError> {
        let experimental = settings::load_machine_in(data_dir)
            .map_err(storage)?
            .settings
            .feature_enabled(Feature::ExperimentalHarnesses);
        let limits = settings::limits_in(data_dir).map_err(storage)?;
        Ok(Self::new(data_dir, project, limits, experimental))
    }

    fn new(data_dir: &'a Path, project: &'a str, limits: Limits, experimental: bool) -> Self {
        Self {
            data_dir,
            project,
            limits,
            experimental,
            descriptions: crate::harness::registered_descriptions(),
        }
    }

    fn list(&self) -> Result<ConfigurationList, ConfigurationError> {
        let enabled = self.enabled();
        Ok(ConfigurationList {
            configurations: self
                .visible()?
                .iter()
                .map(|configuration| self.view(configuration, &enabled))
                .collect(),
            managed_by_policy: self.restricted(),
        })
    }

    fn find(&self, id: &str) -> Result<ConfigurationView, ConfigurationError> {
        let configuration = self.visible_one(id)?;
        Ok(self.view(&configuration, &self.enabled()))
    }

    fn key(&self, id: &str) -> Result<Option<String>, ConfigurationError> {
        let configuration = self.visible_one(id)?;
        let names = secret_names(self.project, &configuration, Credential::Key)?;
        let stored = match names.first() {
            Some(name) => SecretStore::open(self.data_dir)
                .map_err(storage)?
                .read(name)
                .map_err(storage)?,
            None => None,
        };
        Ok(stored.map(|value| value.to_string()))
    }

    fn kinds(&self) -> Result<Vec<KindOption>, ConfigurationError> {
        let enabled = self.enabled();
        let visible = self.visible()?;
        Ok(enabled
            .kinds()
            .into_iter()
            .filter(|kind| !self.restricted() || kind.is_anthropic())
            .map(|kind| {
                let taken = visible.iter().any(|c| c.kind == kind);
                KindOption {
                    kind,
                    name: kind.default_name().to_string(),
                    group: kind.group(),
                    works_with: refs_of(&enabled.working_with(kind)),
                    enabled: !taken,
                    disabled_reason: taken.then(|| ALREADY_CONFIGURED.to_string()),
                }
            })
            .collect())
    }

    fn add(&self, new: NewConfiguration) -> Result<ConfigurationView, ConfigurationError> {
        if self.restricted() && !new.kind.is_anthropic() {
            return Err(ConfigurationError::ManagedByPolicy);
        }
        if !self.enabled().kinds().contains(&new.kind) {
            return Err(ConfigurationError::KindNotOffered(new.kind));
        }
        let id = Configuration::unused_id(new.kind, &self.stored()?);
        let mut configuration = built(id, &new)?;
        let writes = self.planned_writes(
            &mut configuration,
            [
                (Credential::Key, change_of(new.api_key)),
                (Credential::Headers, change_of(new.custom_headers)),
            ],
        )?;
        self.section()?
            .add(configuration.clone())
            .map_err(ConfigurationError::Invalid)?;
        self.write_secrets(&configuration, &writes)?;
        let enabled = self.enabled();
        let default = enabled.first_pair(&configuration);
        let added = configuration.clone();
        let stored = self.edit_section(move |section| {
            section
                .add(configuration)
                .map_err(ConfigurationError::Invalid)?;
            if section.default_pair().is_none() {
                if let Some(pair) = default {
                    section.set_default_pair(pair);
                }
            }
            Ok(())
        });
        if stored.is_err() {
            self.discard_secrets(&added, &writes);
        }
        stored?;
        Ok(self.view(&added, &enabled))
    }

    fn edit(
        &self,
        id: &str,
        edit: ConfigurationEdit,
    ) -> Result<ConfigurationView, ConfigurationError> {
        let mut configuration = self.visible_one(id)?;
        apply_fields(
            &mut configuration,
            edit.name,
            edit.base_url,
            edit.model,
            edit.context_tokens,
        )?;
        validate_complete(&configuration).map_err(invalid)?;
        let writes = self.planned_writes(
            &mut configuration,
            [
                (Credential::Key, edit.api_key),
                (Credential::Headers, edit.custom_headers),
            ],
        )?;
        let default_follows = !self.default_model_pinned()?;
        self.section()?
            .replace(configuration.clone(), default_follows)
            .map_err(ConfigurationError::Invalid)?;
        self.write_secrets(&configuration, &writes)?;
        let changed = configuration.clone();
        self.edit_section(move |section| {
            section
                .replace(configuration, default_follows)
                .map_err(ConfigurationError::Invalid)
        })?;
        Ok(self.view(&changed, &self.enabled()))
    }

    fn remove(&self, id: &str) -> Result<(), ConfigurationError> {
        let configuration = self.visible_one(id)?;
        let wanted = id.to_string();
        self.edit_section(move |section| {
            section
                .remove(&wanted)
                .map(|_| ())
                .ok_or(ConfigurationError::Unknown(wanted))
        })?;
        self.delete_secrets(&configuration);
        Ok(())
    }

    fn adopt_subscription(&self) -> Result<bool, ConfigurationError> {
        let mut outcome = Ok(false);
        let saved = settings::update_in(self.data_dir, self.project, |stored| {
            let section = stored
                .llm
                .get_or_insert_with(|| LlmSettings::evidenced_in(self.data_dir, self.project));
            outcome = self.with_subscription(section);
        });
        match saved {
            Ok(_) => outcome.map_err(ConfigurationError::Invalid),
            Err(SettingsError::Locked { field }) => {
                log::info!("the organization sets {field}, the sign-in adds no configuration");
                Ok(false)
            }
            Err(error) => Err(storage(error)),
        }
    }

    fn with_subscription(&self, section: &mut LlmSettings) -> Result<bool, String> {
        let is_subscription = |c: &&Configuration| c.kind == Kind::AnthropicSubscription;
        let subscription = match section.configurations().iter().find(is_subscription) {
            Some(existing) => existing.clone(),
            None => {
                let kind = Kind::AnthropicSubscription;
                let id = Configuration::unused_id(kind, section.configurations());
                let added = Configuration::new(id, kind);
                section.add(added.clone())?;
                added
            }
        };
        let default = self
            .enabled()
            .first_pair(&subscription)
            .filter(|_| !self.has_default(section));
        let became_default = default.is_some();
        if let Some(pair) = default {
            section.set_default_pair(pair);
        }
        Ok(became_default)
    }

    fn has_default(&self, section: &LlmSettings) -> bool {
        section.default_pair().is_some_and(|pair| {
            section
                .configurations()
                .iter()
                .filter(|c| !self.restricted() || c.kind.is_anthropic())
                .any(|c| c.id == pair.configuration_id)
        })
    }

    fn sign_out(&self, id: &str) -> Result<(), ConfigurationError> {
        let configuration = self.visible_one(id)?;
        let plugin = owner_plugin(configuration.kind)
            .ok_or(ConfigurationError::NoHarnessPlugin(configuration.kind))?;
        crate::claude_home::remove_credentials_in(self.data_dir, self.project, plugin.manifest())
            .map(|_| ())
            .map_err(storage)
    }

    fn enabled(&self) -> EnabledHarnesses<'_> {
        EnabledHarnesses::of(&self.descriptions, self.experimental)
    }

    fn visible(&self) -> Result<Vec<Configuration>, ConfigurationError> {
        let mut all = self.stored()?;
        if self.restricted() {
            all.retain(|c| c.kind.is_anthropic());
        }
        Ok(all)
    }

    fn stored(&self) -> Result<Vec<Configuration>, ConfigurationError> {
        let loaded = settings::load_in(self.data_dir, self.project)
            .map_err(storage)?
            .settings;
        Ok(crate::llm_selection::configurations_of(&loaded))
    }

    fn default_model_pinned(&self) -> Result<bool, ConfigurationError> {
        let pinned = settings::load_in(self.data_dir, self.project)
            .map_err(storage)?
            .pinned_default();
        Ok(pinned.is_some_and(|pin| pin.model().is_some()))
    }

    fn restricted(&self) -> bool {
        self.limits.restricts_llm_to_anthropic()
    }

    fn view(
        &self,
        configuration: &Configuration,
        enabled: &EnabledHarnesses<'_>,
    ) -> ConfigurationView {
        ConfigurationView {
            id: configuration.id.clone(),
            kind: configuration.kind,
            group: configuration.kind.group(),
            name: configuration.name.clone(),
            base_url: configuration.base_url.clone(),
            model: configuration.model.clone(),
            context_tokens: configuration.context_tokens,
            has_api_key: configuration.has_api_key,
            has_custom_headers: configuration.has_custom_headers,
            status: self.status(configuration),
            works_with: refs_of(&enabled.working_with(configuration.kind)),
            can_sign_in: owner_plugin(configuration.kind).is_some(),
        }
    }

    fn status(&self, configuration: &Configuration) -> ConfigurationStatus {
        match configuration.kind.group() {
            KindGroup::Subscription => {
                let signed_in = owner_plugin(configuration.kind).is_some_and(|plugin| {
                    crate::claude_home::has_login_proof_in(
                        self.data_dir,
                        self.project,
                        plugin.manifest(),
                    )
                });
                if signed_in {
                    ConfigurationStatus::SignedIn
                } else {
                    ConfigurationStatus::NotSignedIn
                }
            }
            KindGroup::ApiKey if configuration.has_api_key => ConfigurationStatus::KeyOk,
            KindGroup::ApiKey => ConfigurationStatus::KeyMissing,
            KindGroup::OwnServer if configuration.base_url.is_some() => {
                ConfigurationStatus::ServerConfigured
            }
            KindGroup::OwnServer => ConfigurationStatus::ServerMissing,
        }
    }

    fn visible_one(&self, id: &str) -> Result<Configuration, ConfigurationError> {
        self.visible()?
            .into_iter()
            .find(|c| c.id == id)
            .ok_or_else(|| ConfigurationError::Unknown(id.to_string()))
    }

    fn section(&self) -> Result<LlmSettings, ConfigurationError> {
        let mut loaded = settings::load_in(self.data_dir, self.project)
            .map_err(storage)?
            .settings;
        Ok(loaded.llm_section_mut().clone())
    }

    fn planned_writes(
        &self,
        configuration: &mut Configuration,
        changes: [(Credential, CredentialChange); 2],
    ) -> Result<Vec<SecretWrite>, ConfigurationError> {
        let writes = changes
            .into_iter()
            .filter_map(|(credential, change)| secret_write(credential, change).transpose())
            .collect::<Result<Vec<_>, _>>()?;
        writes
            .iter()
            .try_for_each(|write| ensure_key_fits(configuration.kind, write))?;
        writes
            .iter()
            .try_for_each(|write| self.ensure_stored_for(configuration, write.credential))?;
        writes
            .iter()
            .for_each(|write| mark_presence(configuration, write));
        Ok(writes)
    }

    fn ensure_stored_for(
        &self,
        configuration: &Configuration,
        credential: Credential,
    ) -> Result<(), ConfigurationError> {
        if secret_names(self.project, configuration, credential)?.is_empty() {
            return Err(ConfigurationError::Invalid(format!(
                "{} takes no {}",
                configuration.kind.default_name(),
                credential.label()
            )));
        }
        Ok(())
    }

    fn write_secrets(
        &self,
        configuration: &Configuration,
        writes: &[SecretWrite],
    ) -> Result<(), ConfigurationError> {
        writes.iter().try_for_each(|write| {
            let store = SecretStore::open(self.data_dir).map_err(storage)?;
            secret_names(self.project, configuration, write.credential)?
                .iter()
                .try_for_each(|name| match &write.value {
                    Some(value) => store.write(name, value).map_err(storage),
                    None => store.delete(name).map_err(storage),
                })
        })
    }

    fn edit_section<T>(
        &self,
        change: impl FnOnce(&mut LlmSettings) -> Result<T, ConfigurationError>,
    ) -> Result<T, ConfigurationError> {
        let mut outcome = None;
        settings::update_in(self.data_dir, self.project, |stored| {
            let before = stored.llm.clone();
            let result = change(stored.llm_section_mut());
            if result.is_err() {
                stored.llm = before;
            }
            outcome = Some(result);
        })
        .map_err(storage)?;
        outcome.unwrap_or_else(|| {
            Err(ConfigurationError::Storage(
                "the change was not applied".into(),
            ))
        })
    }

    fn discard_secrets(&self, configuration: &Configuration, writes: &[SecretWrite]) {
        let removals: Vec<SecretWrite> = writes
            .iter()
            .filter(|write| write.value.is_some())
            .map(|write| SecretWrite {
                credential: write.credential,
                value: None,
            })
            .collect();
        self.delete_logged(configuration, &removals);
    }

    fn delete_logged(&self, configuration: &Configuration, removals: &[SecretWrite]) {
        if let Err(e) = self.write_secrets(configuration, removals) {
            log::warn!(
                "the stored key or headers of the configuration '{}' could not be deleted: {e}",
                configuration.id
            );
        }
    }

    fn delete_secrets(&self, configuration: &Configuration) {
        let removals = [Credential::Key, Credential::Headers].map(|credential| SecretWrite {
            credential,
            value: None,
        });
        self.delete_logged(configuration, &removals);
    }
}

fn built(id: String, new: &NewConfiguration) -> Result<Configuration, ConfigurationError> {
    let mut configuration = Configuration::new(id, new.kind);
    apply_fields(
        &mut configuration,
        new.name.clone(),
        new.base_url.clone(),
        new.model.clone(),
        new.context_tokens,
    )?;
    if new.kind == Kind::OpenRouter && configuration.model.is_none() {
        configuration.model = Some(crate::consts::OPENROUTER_DEFAULT_MODEL.to_string());
    }
    validate_complete(&configuration).map_err(invalid)?;
    validate(std::slice::from_ref(&configuration)).map_err(invalid)?;
    Ok(configuration)
}

fn apply_fields(
    configuration: &mut Configuration,
    name: Option<String>,
    base_url: Option<String>,
    model: Option<String>,
    context_tokens: Option<u32>,
) -> Result<(), ConfigurationError> {
    let before = served_model(configuration);
    apply_name(configuration, name);
    apply_base_url(configuration, base_url)?;
    apply_model(configuration, model)?;
    let stored_window = configuration
        .context_tokens
        .filter(|_| served_model(configuration) == before);
    configuration.context_tokens = context_tokens.or(stored_window);
    Ok(())
}

fn served_model(configuration: &Configuration) -> (Option<String>, Option<String>) {
    let address = configuration
        .base_url
        .as_deref()
        .map(crate::compose::canonicalize_local_base_url);
    (address, configuration.model.clone())
}

fn apply_name(configuration: &mut Configuration, name: Option<String>) {
    if let Some(name) = name {
        configuration.name = name.trim().to_string();
    }
}

fn apply_base_url(
    configuration: &mut Configuration,
    base_url: Option<String>,
) -> Result<(), ConfigurationError> {
    let Some(url) = base_url else {
        return Ok(());
    };
    if configuration.kind != Kind::LocalServer {
        return Err(ConfigurationError::Invalid(format!(
            "{} has no address to change",
            configuration.kind.default_name()
        )));
    }
    crate::compose::validate_base_url(&url)
        .map_err(|e| ConfigurationError::Invalid(e.to_string()))?;
    configuration.base_url = Some(crate::compose::canonicalize_local_base_url(&url));
    Ok(())
}

fn apply_model(
    configuration: &mut Configuration,
    model: Option<String>,
) -> Result<(), ConfigurationError> {
    let Some(model) = model else {
        return Ok(());
    };
    if configuration.kind.is_anthropic() {
        return Err(ConfigurationError::Invalid(
            "an Anthropic configuration stores no model".into(),
        ));
    }
    configuration.model = Some(model.trim().to_string()).filter(|m| !m.is_empty());
    Ok(())
}

fn refs_of(harnesses: &[&HarnessDescription]) -> Vec<HarnessRef> {
    harnesses
        .iter()
        .map(|h| HarnessRef {
            slug: h.slug.clone(),
            name: h.name.clone(),
        })
        .collect()
}

fn owner_plugin(kind: Kind) -> Option<&'static crate::harness::HarnessPlugin> {
    crate::harness::subscription_owner(kind, &crate::harness::registered_plugins())
}

fn secret_names(
    project: &str,
    configuration: &Configuration,
    credential: Credential,
) -> Result<Vec<SecretName>, ConfigurationError> {
    let id = &configuration.id;
    let names = match (configuration.kind, credential) {
        (Kind::AnthropicApiKey, Credential::Key) => vec![SecretName::anthropic_api_key(project)],
        (Kind::OpenRouter | Kind::OpenAiApiKey, Credential::Key) => {
            vec![SecretName::llm_provider_key(project, id)]
        }
        (Kind::LocalServer, Credential::Key) => vec![
            SecretName::local_llm_api_key(project),
            SecretName::llm_provider_key(project, LOCAL_PROVIDER_ID),
        ],
        (Kind::LocalServer, Credential::Headers) => {
            vec![SecretName::local_llm_custom_headers(project)]
        }
        _ => Vec::new(),
    };
    names
        .into_iter()
        .collect::<Result<Vec<_>, _>>()
        .map_err(storage)
}

fn secret_write(
    credential: Credential,
    change: CredentialChange,
) -> Result<Option<SecretWrite>, ConfigurationError> {
    match change {
        CredentialChange::Keep => Ok(None),
        CredentialChange::Remove => Ok(Some(SecretWrite {
            credential,
            value: None,
        })),
        CredentialChange::Replace(raw) => credential
            .clean(&raw)
            .map(|value| {
                Some(SecretWrite {
                    credential,
                    value: Some(value),
                })
            })
            .map_err(invalid),
    }
}

fn ensure_key_fits(kind: Kind, write: &SecretWrite) -> Result<(), ConfigurationError> {
    let too_long = matches!(
        (kind, write.credential),
        (Kind::AnthropicApiKey, Credential::Key)
    ) && write
        .value
        .as_ref()
        .is_some_and(|value| value.len() > crate::consts::MAX_CREDENTIAL_BYTES);
    if too_long {
        Err(ConfigurationError::Invalid(format!(
            "the API key is longer than {} bytes",
            crate::consts::MAX_CREDENTIAL_BYTES
        )))
    } else {
        Ok(())
    }
}

fn mark_presence(configuration: &mut Configuration, write: &SecretWrite) {
    let present = write.value.is_some();
    match write.credential {
        Credential::Key => configuration.has_api_key = present,
        Credential::Headers => configuration.has_custom_headers = present,
    }
}

fn change_of(value: Option<String>) -> CredentialChange {
    value.map_or(CredentialChange::Keep, CredentialChange::Replace)
}

fn invalid(error: ValidationError) -> ConfigurationError {
    ConfigurationError::Invalid(error.to_string())
}

fn storage(error: impl std::fmt::Display) -> ConfigurationError {
    ConfigurationError::Storage(error.to_string())
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "test assertions may unwrap freely")]
mod tests {
    use super::*;
    use speedwave_llm_config::DefaultPair;
    use speedwave_secret_store::secret_exists_in;

    const SENTINEL_KEY: &str = "sk-SENTINEL-key-997";
    const SENTINEL_HEADERS: &str = "X-Org: SENTINEL-headers-997";

    fn project(dir: &Path) {
        settings::register_project_in(dir, "acme", "/tmp/acme").unwrap();
    }

    fn scope(dir: &Path) -> Scope<'_> {
        Scope::new(dir, "acme", Limits::default(), false)
    }

    fn gateway() -> Limits {
        serde_json::from_str(r#"{"llm_egress":{"anthropic_base_url":"https://gw.example/a"}}"#)
            .unwrap()
    }

    fn keyless(kind: Kind) -> NewConfiguration {
        NewConfiguration {
            kind,
            name: None,
            base_url: None,
            model: None,
            context_tokens: None,
            api_key: None,
            custom_headers: None,
        }
    }

    fn local() -> NewConfiguration {
        NewConfiguration {
            base_url: Some("http://host.docker.internal:9000".into()),
            model: Some("llama".into()),
            api_key: Some(SENTINEL_KEY.into()),
            custom_headers: Some(SENTINEL_HEADERS.into()),
            ..keyless(Kind::LocalServer)
        }
    }

    fn open_router() -> NewConfiguration {
        NewConfiguration {
            api_key: Some(SENTINEL_KEY.into()),
            ..keyless(Kind::OpenRouter)
        }
    }

    fn edit_nothing() -> ConfigurationEdit {
        ConfigurationEdit {
            name: None,
            base_url: None,
            model: None,
            context_tokens: None,
            api_key: CredentialChange::Keep,
            custom_headers: CredentialChange::Keep,
        }
    }

    fn stored(dir: &Path, name: anyhow::Result<SecretName>) -> bool {
        secret_exists_in(dir, &name.unwrap())
    }

    fn default_pair(dir: &Path) -> Option<DefaultPair> {
        let loaded = settings::load_in(dir, "acme").unwrap().settings;
        loaded
            .llm
            .as_ref()
            .and_then(LlmSettings::default_pair)
            .cloned()
    }

    fn default_pair_id(dir: &Path) -> Option<String> {
        default_pair(dir).map(|pair| pair.configuration_id)
    }

    fn with_a_window(dir: &Path) {
        project(dir);
        let new = NewConfiguration {
            context_tokens: Some(32_768),
            ..local()
        };
        scope(dir).add(new).unwrap();
    }

    fn kinds_of(dir: &Path) -> Vec<Kind> {
        let list = scope(dir).list().unwrap();
        list.configurations.iter().map(|view| view.kind).collect()
    }

    #[test]
    fn a_sign_in_keeps_the_default_pair_and_adds_the_subscription_beside_it() {
        let dir = tempfile::tempdir().unwrap();
        project(dir.path());
        scope(dir.path()).add(open_router()).unwrap();
        let before = default_pair(dir.path());

        let became_default = scope(dir.path()).adopt_subscription().unwrap();

        assert!(!became_default);
        assert_eq!(default_pair(dir.path()), before);
        assert_eq!(
            kinds_of(dir.path()),
            [Kind::OpenRouter, Kind::AnthropicSubscription]
        );
    }

    #[test]
    fn a_sign_in_beside_an_api_key_leaves_the_key_and_the_default_alone() {
        let dir = tempfile::tempdir().unwrap();
        project(dir.path());
        let key = NewConfiguration {
            api_key: Some(SENTINEL_KEY.into()),
            ..keyless(Kind::AnthropicApiKey)
        };
        scope(dir.path()).add(key).unwrap();
        let before = default_pair(dir.path());

        scope(dir.path()).adopt_subscription().unwrap();
        scope(dir.path()).adopt_subscription().unwrap();

        assert_eq!(default_pair(dir.path()), before);
        assert_eq!(
            kinds_of(dir.path()),
            [Kind::AnthropicApiKey, Kind::AnthropicSubscription]
        );
    }

    #[test]
    fn a_sign_in_gives_a_project_without_a_default_the_subscription() {
        let fresh = tempfile::tempdir().unwrap();
        project(fresh.path());
        let without_default = tempfile::tempdir().unwrap();
        project(without_default.path());
        let subscription = scope(without_default.path())
            .add(keyless(Kind::AnthropicSubscription))
            .unwrap();
        settings::migrate_project_file(without_default.path(), "acme", |file| {
            file["llm"]["default"] = serde_json::Value::Null;
            true
        })
        .unwrap();

        for dir in [&fresh, &without_default] {
            assert!(scope(dir.path()).adopt_subscription().unwrap());

            assert_eq!(
                default_pair(dir.path()),
                Some(DefaultPair {
                    harness: "claude-code".into(),
                    model: None,
                    configuration_id: subscription.id.clone(),
                })
            );
            assert_eq!(kinds_of(dir.path()), [Kind::AnthropicSubscription]);
        }
    }

    #[test]
    fn a_sign_in_under_the_gateway_policy_replaces_a_default_the_policy_hides() {
        let dir = tempfile::tempdir().unwrap();
        project(dir.path());
        scope(dir.path()).add(open_router()).unwrap();

        let became_default = Scope::new(dir.path(), "acme", gateway(), false)
            .adopt_subscription()
            .unwrap();

        assert!(became_default);
        assert_eq!(default_pair_id(dir.path()).as_deref(), Some("anthropic"));
    }

    #[test]
    fn the_default_pair_moves_to_the_new_model_of_its_configuration() {
        let dir = tempfile::tempdir().unwrap();
        with_a_window(dir.path());
        assert_eq!(
            default_pair(dir.path()).unwrap().model.as_deref(),
            Some("llama")
        );

        let edit = ConfigurationEdit {
            model: Some("qwen3".into()),
            ..edit_nothing()
        };
        scope(dir.path()).edit("local", edit).unwrap();

        assert_eq!(
            default_pair(dir.path()).unwrap().model.as_deref(),
            Some("qwen3")
        );
    }

    #[test]
    fn a_save_that_leaves_the_model_and_the_address_keeps_the_stored_window() {
        let dir = tempfile::tempdir().unwrap();
        with_a_window(dir.path());
        let same = |name: &str| ConfigurationEdit {
            name: Some(name.into()),
            base_url: Some("http://host.docker.internal:9000".into()),
            model: Some("llama".into()),
            ..edit_nothing()
        };

        let renamed = scope(dir.path()).edit("local", same("Lab")).unwrap();

        assert_eq!(renamed.name, "Lab");
        assert_eq!(renamed.context_tokens, Some(32_768));
    }

    #[test]
    fn a_new_model_or_a_new_address_drops_the_stored_window_unless_the_save_gives_one() {
        for (model, base_url, given, expected) in [
            (Some("qwen3"), None, None, None),
            (None, Some("http://host.docker.internal:9001"), None, None),
            (Some("qwen3"), None, Some(8_192), Some(8_192)),
            (None, None, Some(8_192), Some(8_192)),
        ] {
            let dir = tempfile::tempdir().unwrap();
            with_a_window(dir.path());
            let edit = ConfigurationEdit {
                model: model.map(Into::into),
                base_url: base_url.map(Into::into),
                context_tokens: given,
                ..edit_nothing()
            };

            let edited = scope(dir.path()).edit("local", edit).unwrap();

            assert_eq!(edited.context_tokens, expected, "{model:?} {base_url:?}");
        }
    }

    fn secret_text(dir: &Path, name: anyhow::Result<SecretName>) -> Option<String> {
        let store = SecretStore::open(dir).unwrap();
        store
            .read(&name.unwrap())
            .unwrap()
            .map(|value| value.to_string())
    }

    fn anthropic_key(key: &str) -> NewConfiguration {
        NewConfiguration {
            api_key: Some(key.into()),
            ..keyless(Kind::AnthropicApiKey)
        }
    }

    #[test]
    fn a_local_server_is_added_with_its_key_headers_and_a_default_pair() {
        let dir = tempfile::tempdir().unwrap();
        project(dir.path());

        let view = scope(dir.path()).add(local()).unwrap();

        assert_eq!(view.id, "local");
        assert!(view.has_api_key && view.has_custom_headers);
        assert_eq!(view.status, ConfigurationStatus::ServerConfigured);
        let works_with: Vec<_> = view.works_with.iter().map(|h| h.slug.as_str()).collect();
        assert_eq!(works_with, ["claude-code"]);
        assert!(stored(dir.path(), SecretName::local_llm_api_key("acme")));
        assert!(stored(
            dir.path(),
            SecretName::local_llm_custom_headers("acme")
        ));
        assert_eq!(default_pair_id(dir.path()).as_deref(), Some("local"));
    }

    #[test]
    fn openrouter_without_a_model_gets_the_default_model() {
        let dir = tempfile::tempdir().unwrap();
        project(dir.path());

        let view = scope(dir.path()).add(open_router()).unwrap();

        assert_eq!(
            view.model.as_deref(),
            Some(crate::consts::OPENROUTER_DEFAULT_MODEL)
        );
        assert_eq!(view.status, ConfigurationStatus::KeyOk);
        assert!(stored(
            dir.path(),
            SecretName::llm_provider_key("acme", "openrouter")
        ));
    }

    #[test]
    fn a_second_configuration_of_one_kind_is_refused_and_the_menu_says_why() {
        let dir = tempfile::tempdir().unwrap();
        project(dir.path());
        scope(dir.path()).add(open_router()).unwrap();

        let refused = scope(dir.path()).add(open_router());
        let menu = scope(dir.path()).kinds().unwrap();

        assert!(matches!(refused, Err(ConfigurationError::Invalid(_))));
        let option = menu.iter().find(|o| o.kind == Kind::OpenRouter).unwrap();
        assert!(!option.enabled);
        assert_eq!(option.disabled_reason.as_deref(), Some(ALREADY_CONFIGURED));
    }

    #[test]
    fn a_kind_no_enabled_harness_accepts_is_not_offered_and_not_added() {
        let dir = tempfile::tempdir().unwrap();
        project(dir.path());

        let menu = scope(dir.path()).kinds().unwrap();
        let refused = scope(dir.path()).add(keyless(Kind::ChatgptSubscription));

        assert!(menu.iter().all(|o| o.kind != Kind::ChatgptSubscription));
        assert!(matches!(
            refused,
            Err(ConfigurationError::KindNotOffered(_))
        ));
    }

    #[test]
    fn a_policy_hides_other_kinds_in_every_list_and_refuses_changing_them() {
        let dir = tempfile::tempdir().unwrap();
        project(dir.path());
        scope(dir.path()).add(open_router()).unwrap();
        let managed = Scope::new(dir.path(), "acme", gateway(), false);

        let menu = managed.kinds().unwrap();
        let list = managed.list().unwrap();
        let refused = managed.add(local());

        assert!(menu.iter().all(|o| o.kind.is_anthropic()));
        assert!(list.managed_by_policy);
        assert!(list.configurations.is_empty());
        assert!(matches!(refused, Err(ConfigurationError::ManagedByPolicy)));
        assert!(matches!(
            managed.edit("openrouter", edit_nothing()),
            Err(ConfigurationError::Unknown(_))
        ));
        assert!(matches!(
            managed.remove("openrouter"),
            Err(ConfigurationError::Unknown(_))
        ));
        assert!(matches!(
            managed.find("openrouter"),
            Err(ConfigurationError::Unknown(_))
        ));
    }

    #[test]
    fn an_edit_renames_replaces_and_removes_stored_values() {
        let dir = tempfile::tempdir().unwrap();
        project(dir.path());
        scope(dir.path()).add(local()).unwrap();

        let view = scope(dir.path())
            .edit(
                "local",
                ConfigurationEdit {
                    name: Some("Lab server".into()),
                    model: Some("qwen".into()),
                    api_key: CredentialChange::Remove,
                    custom_headers: CredentialChange::Replace("X-Other: 1".into()),
                    ..edit_nothing()
                },
            )
            .unwrap();

        assert_eq!(view.name, "Lab server");
        assert_eq!(view.model.as_deref(), Some("qwen"));
        assert!(!view.has_api_key && view.has_custom_headers);
        assert!(!stored(dir.path(), SecretName::local_llm_api_key("acme")));
        assert_eq!(scope(dir.path()).find("local").unwrap(), view);
    }

    #[test]
    fn a_subscription_takes_no_key() {
        let dir = tempfile::tempdir().unwrap();
        project(dir.path());
        let mut new = keyless(Kind::AnthropicSubscription);
        new.api_key = Some(SENTINEL_KEY.into());

        let refused = scope(dir.path()).add(new);

        assert!(matches!(refused, Err(ConfigurationError::Invalid(_))));
        assert!(scope(dir.path()).list().unwrap().configurations.is_empty());
    }

    #[test]
    fn removing_a_configuration_deletes_its_secrets_and_its_default() {
        let dir = tempfile::tempdir().unwrap();
        project(dir.path());
        scope(dir.path()).add(open_router()).unwrap();

        scope(dir.path()).remove("openrouter").unwrap();

        assert!(scope(dir.path()).list().unwrap().configurations.is_empty());
        assert!(!stored(
            dir.path(),
            SecretName::llm_provider_key("acme", "openrouter")
        ));
        assert_eq!(default_pair_id(dir.path()), None);
    }

    #[test]
    fn a_subscription_is_signed_out_by_removing_its_credentials() {
        let dir = tempfile::tempdir().unwrap();
        project(dir.path());
        let added = scope(dir.path())
            .add(keyless(Kind::AnthropicSubscription))
            .unwrap();
        assert_eq!(added.status, ConfigurationStatus::NotSignedIn);
        assert!(added.can_sign_in);
        let proof = &crate::harness::claude_code()
            .manifest()
            .credentials
            .login_proof;
        let file = crate::claude_home::claude_home_dir(dir.path(), "acme").join(proof);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, "{}").unwrap();
        let signed_in = scope(dir.path()).find("anthropic").unwrap().status;

        scope(dir.path()).sign_out("anthropic").unwrap();

        assert_eq!(signed_in, ConfigurationStatus::SignedIn);
        assert_eq!(
            scope(dir.path()).find("anthropic").unwrap().status,
            ConfigurationStatus::NotSignedIn
        );
    }

    #[test]
    fn signing_out_of_a_key_configuration_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        project(dir.path());
        scope(dir.path()).add(open_router()).unwrap();

        let refused = scope(dir.path()).sign_out("openrouter");

        assert!(matches!(
            refused,
            Err(ConfigurationError::NoHarnessPlugin(_))
        ));
    }

    #[test]
    fn no_result_carries_a_key_or_a_header_value() {
        let dir = tempfile::tempdir().unwrap();
        project(dir.path());
        let added = scope(dir.path()).add(local()).unwrap();
        scope(dir.path()).add(open_router()).unwrap();

        let shown = [
            serde_json::to_string(&added).unwrap(),
            serde_json::to_string(&scope(dir.path()).list().unwrap()).unwrap(),
            serde_json::to_string(&scope(dir.path()).kinds().unwrap()).unwrap(),
            serde_json::to_string(&scope(dir.path()).find("openrouter").unwrap()).unwrap(),
        ];

        assert!(shown.iter().all(|text| !text.contains("SENTINEL")));
    }

    #[test]
    fn the_stored_key_of_a_configuration_is_read_back() {
        let dir = tempfile::tempdir().unwrap();
        project(dir.path());
        scope(dir.path()).add(open_router()).unwrap();

        let key = scope(dir.path()).key("openrouter").unwrap();

        assert_eq!(key.as_deref(), Some(SENTINEL_KEY));
    }

    #[test]
    fn a_configuration_without_a_key_has_no_stored_key() {
        let dir = tempfile::tempdir().unwrap();
        project(dir.path());
        scope(dir.path())
            .add(keyless(Kind::AnthropicSubscription))
            .unwrap();
        let mut server = local();
        server.api_key = None;
        scope(dir.path()).add(server).unwrap();

        assert_eq!(scope(dir.path()).key("anthropic").unwrap(), None);
        assert_eq!(scope(dir.path()).key("local").unwrap(), None);
    }

    #[test]
    fn the_key_of_a_configuration_the_policy_hides_is_not_read() {
        let dir = tempfile::tempdir().unwrap();
        project(dir.path());
        scope(dir.path()).add(open_router()).unwrap();

        let hidden = Scope::new(dir.path(), "acme", gateway(), false).key("openrouter");

        assert!(matches!(hidden, Err(ConfigurationError::Unknown(_))));
    }

    #[test]
    fn a_key_with_a_control_character_is_refused_before_anything_is_stored() {
        let dir = tempfile::tempdir().unwrap();
        project(dir.path());
        let mut new = open_router();
        new.api_key = Some("sk-a\u{7}b".into());

        let refused = scope(dir.path()).add(new);

        assert!(matches!(refused, Err(ConfigurationError::Invalid(_))));
        assert!(!stored(
            dir.path(),
            SecretName::llm_provider_key("acme", "openrouter")
        ));
    }

    #[test]
    fn a_refused_second_add_leaves_the_stored_key_of_the_first_entry_intact() {
        let dir = tempfile::tempdir().unwrap();
        project(dir.path());
        scope(dir.path())
            .add(anthropic_key("sk-first-111"))
            .unwrap();

        let refused = scope(dir.path()).add(anthropic_key("sk-second-222"));

        assert!(matches!(refused, Err(ConfigurationError::Invalid(_))));
        assert_eq!(
            secret_text(dir.path(), SecretName::anthropic_api_key("acme")).as_deref(),
            Some("sk-first-111")
        );
        assert_eq!(scope(dir.path()).list().unwrap().configurations.len(), 1);
    }

    #[test]
    fn an_anthropic_api_key_over_the_credential_limit_is_refused_on_add_and_edit() {
        let dir = tempfile::tempdir().unwrap();
        project(dir.path());
        let limit = crate::consts::MAX_CREDENTIAL_BYTES;
        let at_limit = "k".repeat(limit);
        let over = "k".repeat(limit + 1);

        let refused_add = scope(dir.path()).add(anthropic_key(&over));
        scope(dir.path()).add(anthropic_key(&at_limit)).unwrap();
        let refused_edit = scope(dir.path()).edit(
            "anthropic-api-key",
            ConfigurationEdit {
                api_key: CredentialChange::Replace(over.clone()),
                ..edit_nothing()
            },
        );

        for refused in [refused_add, refused_edit] {
            assert!(
                matches!(&refused, Err(ConfigurationError::Invalid(text)) if text.contains("4096 bytes")),
                "{:?}",
                refused.map(|_| ())
            );
        }
        assert_eq!(
            secret_text(dir.path(), SecretName::anthropic_api_key("acme")).map(|key| key.len()),
            Some(limit)
        );
    }

    #[test]
    fn a_key_of_another_kind_keeps_the_wider_limit() {
        let dir = tempfile::tempdir().unwrap();
        project(dir.path());
        let mut new = open_router();
        new.api_key = Some("k".repeat(crate::consts::MAX_CREDENTIAL_BYTES + 1));

        let view = scope(dir.path()).add(new).unwrap();

        assert!(view.has_api_key);
    }

    #[test]
    fn an_edit_that_takes_the_model_from_a_local_server_is_refused_and_keeps_it() {
        let dir = tempfile::tempdir().unwrap();
        project(dir.path());
        let added = scope(dir.path()).add(local()).unwrap();

        let refused = scope(dir.path())
            .edit(
                "local",
                ConfigurationEdit {
                    model: Some(" ".into()),
                    ..edit_nothing()
                },
            )
            .unwrap_err();

        assert_eq!(
            refused.to_string(),
            "a local server needs an address and a model"
        );
        assert_eq!(scope(dir.path()).find("local").unwrap(), added);
    }

    #[test]
    fn a_refused_edit_leaves_the_stored_key_as_it_was() {
        let dir = tempfile::tempdir().unwrap();
        project(dir.path());
        scope(dir.path())
            .add(anthropic_key("sk-first-111"))
            .unwrap();

        let refused = scope(dir.path()).edit(
            "anthropic-api-key",
            ConfigurationEdit {
                name: Some("x".repeat(100)),
                api_key: CredentialChange::Replace("sk-other-333".into()),
                ..edit_nothing()
            },
        );

        assert!(matches!(refused, Err(ConfigurationError::Invalid(_))));
        assert_eq!(
            secret_text(dir.path(), SecretName::anthropic_api_key("acme")).as_deref(),
            Some("sk-first-111")
        );
    }

    #[test]
    fn a_model_that_would_read_as_a_command_line_flag_is_refused_on_add_and_edit() {
        let dir = tempfile::tempdir().unwrap();
        project(dir.path());
        let mut flag = local();
        flag.model = Some("--dangerously-skip-permissions".into());

        let added = scope(dir.path()).add(flag);
        scope(dir.path()).add(local()).unwrap();
        let edited = scope(dir.path()).edit(
            "local",
            ConfigurationEdit {
                model: Some("-x".into()),
                ..edit_nothing()
            },
        );
        let control = scope(dir.path()).edit(
            "local",
            ConfigurationEdit {
                model: Some("a\nb".into()),
                ..edit_nothing()
            },
        );

        assert!(matches!(added, Err(ConfigurationError::Invalid(_))));
        assert!(matches!(edited, Err(ConfigurationError::Invalid(_))));
        assert!(matches!(control, Err(ConfigurationError::Invalid(_))));
        assert_eq!(
            scope(dir.path()).find("local").unwrap().model.as_deref(),
            Some("llama")
        );
    }
}

use super::claude_code_rules;

use super::manifest::{parse_harness_manifest, HarnessManifest};

use super::trust;

use speedwave_llm_config::HarnessDescription;

use std::sync::LazyLock;

const CLAUDE_CODE_MANIFEST: &str = include_str!("../../harnesses/claude-code/plugin.json");

/// A harness plugin as Speedwave runs it: the manifest plus the name of the image Speedwave built for it.
#[derive(Debug)]
pub struct HarnessPlugin {
    manifest: HarnessManifest,
    image_name: String,
    rules: &'static dyn HarnessRules,
}

pub(super) trait HarnessRules: std::fmt::Debug + Sync {
    fn validate_session_id(&self, id: &str) -> Result<(), String>;
    fn validate_model(&self, model: &str) -> Result<(), String>;
    fn picker_settings(&self, user_picker: Option<&serde_json::Value>) -> Option<String>;
}

static CLAUDE_CODE: LazyLock<HarnessPlugin> =
    LazyLock::new(|| match parse_harness_manifest(CLAUDE_CODE_MANIFEST) {
        Ok(manifest) => HarnessPlugin::new(
            manifest,
            crate::build::IMAGE_CLAUDE,
            claude_code_rules::rules(),
        ),
        Err(e) => panic!("the bundled Claude Code plugin manifest is invalid: {e:#}"),
    });

impl HarnessPlugin {
    fn new(
        manifest: HarnessManifest,
        image_name: impl Into<String>,
        rules: &'static dyn HarnessRules,
    ) -> Self {
        Self {
            manifest,
            image_name: image_name.into(),
            rules,
        }
    }

    /// The validated manifest.
    pub fn manifest(&self) -> &HarnessManifest {
        &self.manifest
    }

    pub(crate) fn image_name(&self) -> &str {
        &self.image_name
    }

    pub(crate) fn grants_subscription_route(&self) -> bool {
        trust::grants_subscription_route(&self.manifest.slug, &self.image_name)
    }

    pub(crate) fn description(&self) -> HarnessDescription {
        HarnessDescription {
            slug: self.manifest.slug.clone(),
            name: self.manifest.name.clone(),
            accepted_access: self.manifest.model_access.clone(),
            accepted_wire_formats: self.manifest.wire_formats.clone(),
            preinstalled_trusted: self.grants_subscription_route(),
            experimental: trust::is_experimental(&self.manifest.slug),
        }
    }

    pub(crate) fn validate_session_id(&self, id: &str) -> Result<(), String> {
        self.rules.validate_session_id(id)
    }

    pub(crate) fn validate_model(&self, model: &str) -> Result<(), String> {
        self.rules.validate_model(model)
    }

    pub(crate) fn picker_settings(
        &self,
        user_picker: Option<&serde_json::Value>,
    ) -> Option<String> {
        self.rules.picker_settings(user_picker)
    }
}

/// The pinned Claude Code version, the single source of the pin.
pub fn claude_code_version() -> &'static str {
    &claude_code().manifest.version_pin
}

pub(crate) fn registered_descriptions() -> Vec<HarnessDescription> {
    registered_plugins()
        .into_iter()
        .map(HarnessPlugin::description)
        .collect()
}

pub(crate) fn subscription_owner<'a>(
    kind: speedwave_llm_config::Kind,
    plugins: &[&'a HarnessPlugin],
) -> Option<&'a HarnessPlugin> {
    let owner = kind.subscription_owner()?;
    plugins
        .iter()
        .copied()
        .find(|plugin| plugin.manifest().slug == owner && plugin.grants_subscription_route())
}

pub(crate) fn cannot_start_sessions(slug: &str) -> String {
    format!(
        "the harness '{slug}' cannot start sessions yet; only {} does",
        claude_code().manifest().name
    )
}

pub(crate) fn registered_plugin(slug: &str) -> Option<&'static HarnessPlugin> {
    registered_plugins()
        .into_iter()
        .find(|plugin| plugin.manifest().slug == slug)
}

pub(crate) fn registered_plugins() -> Vec<&'static HarnessPlugin> {
    vec![claude_code()]
}

/// The Claude Code plugin that ships with Speedwave.
pub fn claude_code() -> &'static HarnessPlugin {
    &CLAUDE_CODE
}

#[cfg(test)]
pub(crate) mod test_support {
    use super::*;

    pub(crate) fn plugin(manifest: HarnessManifest, image_name: &str) -> HarnessPlugin {
        HarnessPlugin::new(manifest, image_name, claude_code_rules::rules())
    }
}

#[cfg(test)]
#[expect(
    clippy::unwrap_used,
    reason = "test code: panics on failure are acceptable assertions"
)]
mod tests {
    use super::*;
    use speedwave_llm_config::{AccessClass, EnabledHarnesses, Kind, WireFormat};

    #[test]
    fn the_bundled_claude_code_plugin_passes_validation() {
        let manifest = parse_harness_manifest(CLAUDE_CODE_MANIFEST).unwrap();

        assert_eq!(manifest.slug, "claude-code");
        assert_eq!(&manifest, claude_code().manifest());
    }

    #[test]
    fn the_bundled_claude_code_plugin_holds_the_subscription_route() {
        assert!(claude_code().grants_subscription_route());
    }

    #[test]
    fn a_plugin_declaring_the_claude_code_slug_gets_no_subscription_route() {
        let impostor = test_support::plugin(
            claude_code().manifest().clone(),
            "speedwave-harness-claude-code",
        );

        assert_eq!(impostor.manifest().slug, "claude-code");
        assert!(!impostor.grants_subscription_route());
    }

    #[test]
    fn the_bundled_version_pin_is_the_one_the_image_build_receives() {
        let image = &claude_code().manifest().image;
        let def = crate::build::IMAGES
            .iter()
            .find(|img| img.name == claude_code().image_name())
            .unwrap();

        assert_eq!(
            def.build_args,
            [(image.version_arg.as_str(), claude_code_version())]
        );
    }

    #[test]
    fn the_bundled_claude_code_manifest_describes_a_stable_trusted_harness() {
        let description = claude_code().description();

        assert_eq!(description.slug, "claude-code");
        assert!(description.preinstalled_trusted);
        assert!(!description.experimental);
        assert_eq!(
            description.accepted_wire_formats,
            [WireFormat::AnthropicMessages]
        );
        assert_eq!(
            description.accepted_access,
            [AccessClass::ProducerSubscription, AccessClass::ApiKey]
        );
    }

    #[test]
    fn registered_claude_code_accepts_its_four_kinds_only() {
        let descriptions = registered_descriptions();
        let enabled = EnabledHarnesses::of(&descriptions, false);

        assert_eq!(
            enabled.kinds(),
            [
                Kind::AnthropicSubscription,
                Kind::AnthropicApiKey,
                Kind::OpenRouter,
                Kind::LocalServer
            ]
        );
    }

    #[test]
    fn a_subscription_belongs_to_the_preinstalled_plugin_of_its_slug_only() {
        let impostor = test_support::plugin(
            claude_code().manifest().clone(),
            "speedwave-harness-from-another-image",
        );

        let trusted = subscription_owner(Kind::AnthropicSubscription, &[claude_code()]);
        let declared_by_another_image =
            subscription_owner(Kind::AnthropicSubscription, &[&impostor]);
        let no_owner = subscription_owner(Kind::OpenRouter, &[claude_code()]);

        assert_eq!(
            trusted.map(|p| p.manifest().slug.as_str()),
            Some("claude-code")
        );
        assert!(declared_by_another_image.is_none());
        assert!(no_owner.is_none());
    }

    #[test]
    fn an_image_that_is_not_the_preinstalled_one_is_not_trusted() {
        let plugin = test_support::plugin(
            claude_code().manifest().clone(),
            "speedwave-harness-claude-code",
        );

        assert!(!plugin.description().preinstalled_trusted);
        assert!(!plugin.description().accepts(Kind::AnthropicSubscription));
    }
}

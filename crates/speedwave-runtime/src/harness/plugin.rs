use super::claude_code_rules;

use super::codex_rules;

use super::manifest::{parse_harness_manifest, HarnessManifest, LoginCallback};

use super::trust;

use std::sync::LazyLock;

const CLAUDE_CODE_MANIFEST: &str = include_str!("../../harnesses/claude-code/plugin.json");

const CODEX_MANIFEST: &str = include_str!("../../harnesses/codex/plugin.json");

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

static CODEX: LazyLock<HarnessPlugin> =
    LazyLock::new(|| match parse_harness_manifest(CODEX_MANIFEST) {
        Ok(manifest) => {
            HarnessPlugin::new(manifest, crate::build::IMAGE_CODEX, codex_rules::rules())
        }
        Err(e) => panic!("the bundled Codex plugin manifest is invalid: {e:#}"),
    });

static REGISTERED: LazyLock<[&'static HarnessPlugin; 2]> =
    LazyLock::new(|| [claude_code(), codex()]);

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

    /// The name a person gives `speedwave login` to sign in through this harness.
    pub fn login_source(&self) -> &str {
        &self.manifest.login.source
    }

    pub(crate) fn login_callback(&self) -> Option<&LoginCallback> {
        self.manifest.login.callback.as_ref()
    }

    pub(crate) fn image_name(&self) -> &str {
        &self.image_name
    }

    pub(crate) fn grants_subscription_route(&self) -> bool {
        trust::grants_subscription_route(&self.manifest.slug, &self.image_name)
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

/// The Claude Code plugin that ships with Speedwave.
pub fn claude_code() -> &'static HarnessPlugin {
    &CLAUDE_CODE
}

/// The Codex plugin that ships with Speedwave.
pub fn codex() -> &'static HarnessPlugin {
    &CODEX
}

/// Every harness plugin that ships with Speedwave, Claude Code first.
pub fn registered_plugins() -> &'static [&'static HarnessPlugin] {
    REGISTERED.as_slice()
}

/// The registered plugin that signs in under `source`.
pub fn plugin_for_login_source(source: &str) -> Option<&'static HarnessPlugin> {
    registered_plugins()
        .iter()
        .copied()
        .find(|plugin| plugin.login_source() == source)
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
    fn the_bundled_codex_plugin_passes_validation_and_holds_the_subscription_route() {
        let manifest = parse_harness_manifest(CODEX_MANIFEST).unwrap();

        assert_eq!(manifest.slug, "codex");
        assert_eq!(&manifest, codex().manifest());
        assert!(codex().grants_subscription_route());
    }

    #[test]
    fn a_plugin_declaring_the_codex_slug_with_another_image_gets_no_subscription_route() {
        let impostor = test_support::plugin(codex().manifest().clone(), "speedwave-harness-codex");

        assert_eq!(impostor.manifest().slug, "codex");
        assert!(!impostor.grants_subscription_route());
    }

    #[test]
    fn every_registered_plugin_has_its_own_login_source() {
        let sources: Vec<&str> = registered_plugins()
            .iter()
            .map(|plugin| plugin.login_source())
            .collect();

        assert_eq!(sources, ["anthropic", "chatgpt"]);
        for plugin in registered_plugins() {
            let found = plugin_for_login_source(plugin.login_source()).unwrap();
            assert_eq!(found.manifest().slug, plugin.manifest().slug);
        }
        assert!(plugin_for_login_source("openai").is_none());
        assert!(plugin_for_login_source("").is_none());
    }

    #[test]
    fn the_registry_holds_both_bundled_plugins_with_distinct_slugs_and_images() {
        let slugs: Vec<&str> = registered_plugins()
            .iter()
            .map(|plugin| plugin.manifest().slug.as_str())
            .collect();
        let images: Vec<&str> = registered_plugins()
            .iter()
            .map(|plugin| plugin.image_name())
            .collect();

        assert_eq!(slugs, ["claude-code", "codex"]);
        assert_eq!(
            images,
            [crate::build::IMAGE_CLAUDE, crate::build::IMAGE_CODEX]
        );
    }
}

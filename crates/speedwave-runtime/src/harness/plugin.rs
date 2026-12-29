use super::claude_code_rules;

use super::manifest::{parse_harness_manifest, HarnessManifest};

use super::trust;

use std::sync::LazyLock;

pub(super) const CLAUDE_CODE_MANIFEST: &str =
    include_str!("../../harnesses/claude-code/plugin.json");

/// A harness plugin as Speedwave runs it: the manifest plus the name of the image Speedwave
/// built for it. The image name comes from the build catalog, never from the manifest.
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

    /// Name of the image Speedwave built for this plugin, without a tag.
    pub fn image_name(&self) -> &str {
        &self.image_name
    }

    /// True when the trusted-harness list names both this plugin's slug and its image.
    pub fn grants_subscription_route(&self) -> bool {
        trust::grants_subscription_route(&self.manifest.slug, &self.image_name)
    }

    /// Accepts the session ids this harness writes.
    pub fn validate_session_id(&self, id: &str) -> Result<(), String> {
        self.rules.validate_session_id(id)
    }

    /// Accepts the model ids this harness takes at launch.
    pub fn validate_model(&self, model: &str) -> Result<(), String> {
        self.rules.validate_model(model)
    }

    /// The settings document that adds this harness's own rows to the model picker, if any.
    pub fn picker_settings(&self, user_picker: Option<&serde_json::Value>) -> Option<String> {
        self.rules.picker_settings(user_picker)
    }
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

/// The pinned Claude Code version, the single source of the pin.
pub fn claude_code_version() -> &'static str {
    &claude_code().manifest.version_pin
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
}

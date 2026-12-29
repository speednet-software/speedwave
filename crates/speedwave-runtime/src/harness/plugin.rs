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
}

impl HarnessPlugin {
    pub(crate) fn new(manifest: HarnessManifest, image_name: impl Into<String>) -> Self {
        Self {
            manifest,
            image_name: image_name.into(),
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
}

static CLAUDE_CODE: LazyLock<HarnessPlugin> =
    LazyLock::new(|| match parse_harness_manifest(CLAUDE_CODE_MANIFEST) {
        Ok(manifest) => HarnessPlugin::new(manifest, crate::build::IMAGE_CLAUDE),
        Err(e) => panic!("the bundled Claude Code plugin manifest is invalid: {e:#}"),
    });

/// The Claude Code plugin that ships with Speedwave.
pub fn claude_code() -> &'static HarnessPlugin {
    &CLAUDE_CODE
}

/// The pinned Claude Code version, the single source of the pin.
pub fn claude_code_version() -> &'static str {
    &claude_code().manifest.version_pin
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
        let impostor = HarnessPlugin::new(
            claude_code().manifest().clone(),
            "speedwave-harness-claude-code",
        );

        assert_eq!(impostor.manifest().slug, "claude-code");
        assert!(!impostor.grants_subscription_route());
    }

    #[test]
    fn the_interactive_command_starts_the_binary_the_cli_runs_today() {
        assert_eq!(
            claude_code().manifest().interactive.command,
            [crate::consts::CLAUDE_BINARY]
        );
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

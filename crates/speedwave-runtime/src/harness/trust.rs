struct TrustedHarness {
    slug: &'static str,
    image_name: &'static str,
}

const TRUSTED_HARNESSES: &[TrustedHarness] = &[
    TrustedHarness {
        slug: "claude-code",
        image_name: crate::build::IMAGE_CLAUDE,
    },
    TrustedHarness {
        slug: "codex",
        image_name: crate::build::IMAGE_CODEX,
    },
];

pub(super) fn grants_subscription_route(slug: &str, image_name: &str) -> bool {
    TRUSTED_HARNESSES
        .iter()
        .any(|trusted| trusted.slug == slug && trusted.image_name == image_name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_preinstalled_claude_code_image_is_trusted() {
        assert!(grants_subscription_route(
            "claude-code",
            crate::build::IMAGE_CLAUDE
        ));
    }

    #[test]
    fn the_preinstalled_codex_image_is_trusted() {
        assert!(grants_subscription_route(
            "codex",
            crate::build::IMAGE_CODEX
        ));
    }

    #[test]
    fn a_trusted_image_under_the_slug_of_the_other_harness_does_not_grant_the_route() {
        assert!(!grants_subscription_route(
            "codex",
            crate::build::IMAGE_CLAUDE
        ));
        assert!(!grants_subscription_route(
            "claude-code",
            crate::build::IMAGE_CODEX
        ));
    }

    #[test]
    fn the_slug_alone_does_not_grant_the_route() {
        assert!(!grants_subscription_route(
            "claude-code",
            "speedwave-harness-claude-code"
        ));
        assert!(!grants_subscription_route("claude-code", ""));
        assert!(!grants_subscription_route(
            "codex",
            "speedwave-harness-codex"
        ));
    }

    #[test]
    fn the_trusted_image_under_another_slug_does_not_grant_the_route() {
        assert!(!grants_subscription_route(
            "other-harness",
            crate::build::IMAGE_CLAUDE
        ));
    }
}

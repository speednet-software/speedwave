use speedwave_llm_config::CLAUDE_CODE_HARNESS;

struct TrustedHarness {
    slug: &'static str,
    image_name: &'static str,
}

const TRUSTED_HARNESSES: &[TrustedHarness] = &[TrustedHarness {
    slug: CLAUDE_CODE_HARNESS,
    image_name: crate::build::IMAGE_CLAUDE,
}];

const STABLE_HARNESSES: &[&str] = &[CLAUDE_CODE_HARNESS];

pub(super) fn is_experimental(slug: &str) -> bool {
    !STABLE_HARNESSES.contains(&slug)
}

pub(super) fn grants_subscription_route(slug: &str, image_name: &str) -> bool {
    TRUSTED_HARNESSES
        .iter()
        .any(|trusted| trusted.slug == slug && trusted.image_name == image_name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_claude_code_is_stable() {
        assert!(!is_experimental("claude-code"));
        assert!(is_experimental("codex"));
        assert!(is_experimental(""));
    }

    #[test]
    fn the_preinstalled_claude_code_image_is_trusted() {
        assert!(grants_subscription_route(
            "claude-code",
            crate::build::IMAGE_CLAUDE
        ));
    }

    #[test]
    fn the_slug_alone_does_not_grant_the_route() {
        assert!(!grants_subscription_route(
            "claude-code",
            "speedwave-harness-claude-code"
        ));
        assert!(!grants_subscription_route("claude-code", ""));
    }

    #[test]
    fn the_trusted_image_under_another_slug_does_not_grant_the_route() {
        assert!(!grants_subscription_route(
            "other-harness",
            crate::build::IMAGE_CLAUDE
        ));
    }
}

/// The alias that asks for the default model of the account.
pub const DEFAULT_MODEL_ALIAS: &str = "default";

/// Suffix Claude Code appends to a model id to select its 1M context window.
pub const ONE_MILLION_SUFFIX: &str = "[1m]";

const ANTHROPIC_ID_PREFIX: &str = "claude-";

/// A wire model id without its `[1m]` suffixes and without a `-YYYYMMDD` snapshot
/// date: the identity one picker row and one display label stand for.
pub fn canonical_anthropic_model_id(id: &str) -> &str {
    let mut base = id.trim();
    while let Some(stripped) = base.strip_suffix(ONE_MILLION_SUFFIX) {
        base = stripped;
    }
    match base.rsplit_once('-') {
        Some((head, date)) if date.len() == 8 && date.bytes().all(|b| b.is_ascii_digit()) => head,
        _ => base,
    }
}

pub(crate) fn same_model(one: &str, other: &str) -> bool {
    let anthropic = [one, other]
        .iter()
        .all(|id| id.starts_with(ANTHROPIC_ID_PREFIX));
    one == other
        || (anthropic && canonical_anthropic_model_id(one) == canonical_anthropic_model_id(other))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonical_model_id_drops_the_1m_suffix_and_the_snapshot_date() {
        for (wire, canonical) in [
            ("claude-opus-5", "claude-opus-5"),
            ("claude-opus-5[1m]", "claude-opus-5"),
            ("claude-opus-5[1m][1m]", "claude-opus-5"),
            ("claude-opus-5-5[1m]", "claude-opus-5-5"),
            ("claude-haiku-4-5-20251001", "claude-haiku-4-5"),
            ("claude-haiku-4-5-20251001[1m]", "claude-haiku-4-5"),
            (" claude-sonnet-5[1m] ", "claude-sonnet-5"),
            ("claude-fable-5-1", "claude-fable-5-1"),
            ("default", "default"),
            ("opus[1m]", "opus"),
            ("local/qwen3", "local/qwen3"),
            ("claude-opus-4-8-2025100", "claude-opus-4-8-2025100"),
            ("", ""),
            ("[1m]", ""),
        ] {
            assert_eq!(canonical_anthropic_model_id(wire), canonical, "{wire:?}");
        }
    }

    #[test]
    fn an_anthropic_model_is_the_same_with_and_without_the_1m_suffix_and_the_date() {
        assert!(same_model("claude-opus-5", "claude-opus-5[1m]"));
        assert!(same_model("claude-opus-5[1m]", "claude-opus-5"));
        assert!(same_model("claude-haiku-4-5-20251001", "claude-haiku-4-5"));
        assert!(!same_model("claude-opus-5", "claude-opus-5-5"));
        assert!(!same_model("claude-opus-5", "opus"));
    }

    #[test]
    fn a_routed_model_is_the_same_only_letter_by_letter() {
        assert!(same_model("vendor/x", "vendor/x"));
        assert!(!same_model("vendor/x-20250101", "vendor/x"));
        assert!(!same_model("vendor/x[1m]", "vendor/x"));
    }
}

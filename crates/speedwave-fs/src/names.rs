//! Rules for names that become path segments: project names and plugin slugs.

use std::sync::OnceLock;

/// Slug validation: lowercase letters, digits, hyphens. Starts with letter. Max 64 chars.
const SLUG_PATTERN: &str = r"^[a-z][a-z0-9-]{0,63}$";

/// Validates that a project name is safe for filesystem paths and container names. Rejects empty
/// names, names starting with non-alphanumeric chars, names over 63 characters, and path traversal.
pub fn validate_project_name(name: &str) -> anyhow::Result<()> {
    if name.is_empty() {
        anyhow::bail!("project name is empty");
    }
    if name.len() > 63 {
        anyhow::bail!(
            "project name '{}' is too long ({} chars, max 63)",
            name,
            name.len()
        );
    }
    let first = name.as_bytes()[0];
    if !first.is_ascii_lowercase() && !first.is_ascii_digit() {
        if first.is_ascii_uppercase() {
            anyhow::bail!(
                "project name '{}' contains uppercase letter '{}' (container engines require lowercase). Try '{}'",
                name,
                first as char,
                name.to_ascii_lowercase()
            );
        }
        anyhow::bail!("project name '{}' must start with a letter or digit", name);
    }
    if let Some(c) = name.chars().find(|c| {
        !c.is_ascii_lowercase() && !c.is_ascii_digit() && *c != '_' && *c != '.' && *c != '-'
    }) {
        if c.is_ascii_uppercase() {
            anyhow::bail!(
                "project name '{}' contains uppercase letter '{}' (container engines require lowercase). Try '{}'",
                name,
                c,
                name.to_ascii_lowercase()
            );
        }
        anyhow::bail!(
            "project name '{}' contains invalid character '{}' (only a-z, 0-9, _, ., - allowed)",
            name,
            c
        );
    }
    if name.contains("..") {
        anyhow::bail!("project name '{}' contains path traversal", name);
    }
    Ok(())
}

/// Public predicate version of [`validate_slug`], for callers wanting a `bool` rather than
/// `Result<()>` (e.g. defense-in-depth checks in worker spec hooks).
pub fn is_valid_slug(slug: &str) -> bool {
    validate_slug(slug).is_ok()
}

/// Validates a plugin slug against the one slug pattern.
pub fn validate_slug(slug: &str) -> anyhow::Result<()> {
    static SLUG_RE: OnceLock<Result<regex::Regex, regex::Error>> = OnceLock::new();
    let re = SLUG_RE
        .get_or_init(|| regex::Regex::new(SLUG_PATTERN))
        .as_ref()
        .map_err(|e| anyhow::anyhow!("invalid SLUG_PATTERN regex: {e}"))?;
    if !re.is_match(slug) {
        anyhow::bail!(
            "Invalid plugin slug '{}': must match {} (lowercase, starts with letter, max 64 chars)",
            slug,
            SLUG_PATTERN
        );
    }
    Ok(())
}

#[cfg(test)]
#[expect(
    clippy::unwrap_used,
    reason = "tests assert error branches via unwrap_err"
)]
mod tests {
    use super::*;

    #[test]
    fn test_validate_project_name_valid() {
        assert!(validate_project_name("my-project").is_ok());
        assert!(validate_project_name("project_1.0").is_ok());
        assert!(validate_project_name("a").is_ok());
    }

    #[test]
    fn test_validate_project_name_uppercase_rejected() {
        let err = validate_project_name("MyProject").unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("uppercase"), "should mention uppercase: {msg}");
        assert!(msg.contains("myproject"), "should suggest lowercase: {msg}");
    }

    #[test]
    fn test_validate_project_name_empty() {
        assert!(validate_project_name("").is_err());
    }

    #[test]
    fn test_validate_project_name_starts_with_special() {
        assert!(validate_project_name("-project").is_err());
        assert!(validate_project_name(".hidden").is_err());
    }

    #[test]
    fn test_validate_project_name_invalid_chars() {
        assert!(validate_project_name("my project").is_err());
        assert!(validate_project_name("path/name").is_err());
        assert!(validate_project_name("caf\u{00e9}").is_err());
    }

    #[test]
    fn test_validate_project_name_max_length_ok() {
        let name = "a".repeat(63);
        assert!(validate_project_name(&name).is_ok());
    }

    #[test]
    fn test_validate_project_name_too_long() {
        let name = "a".repeat(64);
        let err = validate_project_name(&name).unwrap_err();
        assert!(err.to_string().contains("too long"));
    }

    #[test]
    fn test_validate_project_name_path_traversal() {
        assert!(validate_project_name("..").is_err());
        assert!(validate_project_name("a..b").is_err());
    }

    #[test]
    fn test_slug_validation_valid() {
        assert!(validate_slug("example-plugin").is_ok());
        assert!(validate_slug("my-plugin").is_ok());
        assert!(validate_slug("a").is_ok());
        assert!(validate_slug("plugin123").is_ok());
    }

    #[test]
    fn test_slug_validation_invalid() {
        assert!(validate_slug("").is_err(), "empty");
        assert!(validate_slug("UPPERCASE").is_err(), "uppercase");
        assert!(validate_slug("123start").is_err(), "starts with digit");
        assert!(validate_slug("-dash").is_err(), "starts with dash");
        assert!(validate_slug("has space").is_err(), "has space");
        assert!(validate_slug("has_underscore").is_err(), "has underscore");
        assert!(
            validate_slug(&"a".repeat(65)).is_err(),
            "too long (65 chars)"
        );
    }
}

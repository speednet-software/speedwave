pub use speedwave_fs::validate_project_name;

pub(crate) fn reject_control_chars(value: &str, field: &str) -> anyhow::Result<()> {
    if value.chars().any(|c| c.is_control()) {
        anyhow::bail!("{field} must not contain control characters");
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
    fn test_reject_control_chars() {
        assert!(reject_control_chars("/tmp/ok", "Project directory").is_ok());
        for bad in ["a\nb", "a\rb", "a\0b", "a\tb"] {
            let err = reject_control_chars(bad, "Project directory").unwrap_err();
            assert!(
                err.to_string().contains("control characters"),
                "for {bad:?}"
            );
        }
    }
}

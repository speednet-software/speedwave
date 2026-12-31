//! The configuration the adapter writes for a Codex run outside a session.

#![expect(
    clippy::unwrap_used,
    reason = "test code: panics on setup failure are acceptable"
)]

use speedwave_codex_adapter::{write_config, Environment};

fn environment(home: &std::path::Path, access: Option<&str>) -> Environment {
    Environment {
        codex_home: Some(home.to_path_buf()),
        responses_base_url: Some("http://proxy:4000/r/cfg-1/v1".to_string()),
        mcp_hub_port: Some("4000".to_string()),
        responses_access: access.map(str::to_string),
    }
}

#[test]
fn the_written_config_routes_codex_to_the_proxy() {
    let home = tempfile::tempdir().unwrap();

    write_config(&environment(home.path(), Some("chatgpt"))).unwrap();

    let text = std::fs::read_to_string(home.path().join("config.toml")).unwrap();
    let config: toml::Table = text.parse().unwrap();
    assert_eq!(config["model_provider"].as_str(), Some("speedwave"));
    assert_eq!(
        config["model_providers"]["speedwave"]["base_url"].as_str(),
        Some("http://proxy:4000/r/cfg-1/v1")
    );
}

#[test]
fn a_config_without_an_access_mode_is_refused_and_writes_nothing() {
    let home = tempfile::tempdir().unwrap();

    let error = write_config(&environment(home.path(), None)).unwrap_err();

    assert!(error.contains("SPEEDWAVE_RESPONSES_ACCESS"));
    assert!(!home.path().join("config.toml").exists());
}

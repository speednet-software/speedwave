use speedwave_runtime::api::config;
use speedwave_runtime::api::consts;
use speedwave_runtime::api::harness::{self, Interactive};
use speedwave_runtime::api::runtime::LockedRuntime;
use speedwave_runtime::api::settings::{self, ProjectSettings};

use super::session;
use crate::project_command::ProjectContext;
use crate::{cli_logger, redact_err, terminal_restore};

#[cfg(windows)]
const LOGIN_PASTE_STEP: &[&str] = &[
    "2. Paste it at the \"Paste code here\" prompt with Ctrl+Shift+V",
    "   or a right-click, then press Enter. Plain Ctrl+V may not paste there.",
];

#[cfg(not(windows))]
const LOGIN_PASTE_STEP: &[&str] =
    &["2. Paste it at the \"Paste code here\" prompt with Cmd+V, then press Enter."];

pub(super) fn run(project: ProjectContext, runtime: LockedRuntime) -> anyhow::Result<()> {
    if let Err(e) = select_anthropic_after_login(&project.name) {
        err!(
            "Login failed: could not select Anthropic: {}",
            redact_err(&e)
        );
        std::process::exit(1);
    }
    let mut started = session::bring_up(&project, &runtime)?;

    err!("{}", login_instructions());
    let interactive = Interactive::login(harness::claude_code())
        .ok_or_else(|| anyhow::anyhow!("the harness has no sign-in"))?;
    let terminal = cli_logger::hand_over_terminal();
    let status_result = interactive.run(&runtime, &started.container_name);
    terminal_restore::sanitize_host_terminal();
    drop(terminal);
    session::reap_instance(&interactive, &runtime, &started.container_name);
    started.release_detector_at_exit();
    let status = status_result?;
    std::process::exit(
        status
            .code()
            .unwrap_or(if status.success() { 0 } else { 1 }),
    )
}

fn select_anthropic_after_login(project: &str) -> anyhow::Result<()> {
    let evidence = config::AnthropicEvidence::detect_in(consts::data_dir().as_path(), project);
    settings::update(project, |settings| {
        select_anthropic_in(settings, evidence);
    })?;
    Ok(())
}

fn select_anthropic_in(
    settings: &mut ProjectSettings,
    evidence: config::AnthropicEvidence,
) -> bool {
    let claude = settings.claude.get_or_insert_with(Default::default);
    let llm = claude.llm.get_or_insert_with(Default::default);
    let migrated = config::migrate_llm(llm, evidence);
    let selected = llm.set_active_to_anthropic();
    selected || migrated
}

fn login_instructions() -> String {
    let mut lines = vec![
        "Anthropic sign-in".to_string(),
        String::new(),
        "1. Open the link printed below, sign in and copy the code it shows.".to_string(),
    ];
    lines.extend(LOGIN_PASTE_STEP.iter().map(|line| line.to_string()));
    lines.push("3. Close this terminal when sign-in is done.".to_string());
    framed(&lines)
}

fn framed(lines: &[String]) -> String {
    let width = lines
        .iter()
        .map(|line| line.chars().count())
        .max()
        .unwrap_or(0);
    let rule = "─".repeat(width + 2);
    let body: String = lines
        .iter()
        .map(|line| format!("│ {line:<width$} │\n"))
        .collect();
    format!("┌{rule}┐\n{body}└{rule}┘")
}

#[cfg(test)]
#[expect(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test fixtures assert on setup that must not silently fail"
)]
mod tests {
    use super::*;

    #[test]
    fn framed_pads_every_line_to_the_widest_one() {
        let boxed = framed(&["ab".to_string(), "abcd".to_string(), String::new()]);
        let rows: Vec<&str> = boxed.lines().collect();
        assert_eq!(
            rows,
            ["┌──────┐", "│ ab   │", "│ abcd │", "│      │", "└──────┘"]
        );
    }

    #[test]
    fn framed_counts_characters_not_bytes() {
        let boxed = framed(&["zażółć".to_string(), "abcdef".to_string()]);
        let widths: Vec<usize> = boxed.lines().map(|row| row.chars().count()).collect();
        assert!(widths.iter().all(|w| *w == widths[0]), "{boxed}");
    }

    #[test]
    fn framed_without_lines_is_an_empty_box() {
        assert_eq!(framed(&[]), "┌──┐\n└──┘");
    }

    #[test]
    fn login_instructions_fit_an_80_column_terminal() {
        let boxed = login_instructions();
        let widest = boxed.lines().map(|row| row.chars().count()).max();
        assert!(widest.is_some_and(|w| w <= 80), "{boxed}");
    }

    fn settings_with(claude: Option<config::ClaudeOverrides>) -> ProjectSettings {
        ProjectSettings {
            claude,
            ..Default::default()
        }
    }

    fn llm_of(settings: &ProjectSettings) -> &config::LlmConfig {
        settings.claude.as_ref().unwrap().llm.as_ref().unwrap()
    }

    #[test]
    fn select_anthropic_in_creates_llm_override_for_fresh_project() {
        let mut settings = settings_with(None);
        assert!(select_anthropic_in(
            &mut settings,
            config::AnthropicEvidence::None
        ));
        let llm = llm_of(&settings);
        assert!(!llm.is_unconfigured());
        assert_eq!(
            llm.active.as_ref().unwrap().provider_id,
            config::ANTHROPIC_PROVIDER_ID,
            "fresh project must select anthropic, not just stop being fresh"
        );
    }

    #[test]
    fn select_anthropic_in_creates_llm_override_when_claude_present_but_llm_absent() {
        let mut settings = settings_with(Some(config::ClaudeOverrides {
            env: None,
            settings: None,
            llm: None,
        }));
        assert!(select_anthropic_in(
            &mut settings,
            config::AnthropicEvidence::None
        ));
        assert!(!llm_of(&settings).is_unconfigured());
    }

    #[test]
    fn select_anthropic_in_reactivates_explicit_logout() {
        let llm = config::LlmConfig {
            schema_version: Some(config::LLM_SCHEMA_VERSION),
            providers: vec![config::LlmProviderEntry {
                id: config::ANTHROPIC_PROVIDER_ID.to_string(),
                kind: config::LlmProviderKind::AnthropicOauth,
                base_url: None,
                model: None,
                has_api_key: false,
                context_tokens: None,
                has_custom_headers: false,
            }],
            active: None,
            ..Default::default()
        };
        assert!(
            llm.is_unconfigured(),
            "precondition: logged-out is unconfigured"
        );
        let mut settings = settings_with(Some(config::ClaudeOverrides {
            env: None,
            settings: None,
            llm: Some(llm),
        }));
        assert!(select_anthropic_in(
            &mut settings,
            config::AnthropicEvidence::None
        ));
        assert!(!llm_of(&settings).is_unconfigured());
    }

    #[test]
    fn select_anthropic_in_preserves_raw_v1_local_config() {
        let mut settings = settings_with(Some(config::ClaudeOverrides {
            env: None,
            settings: None,
            llm: Some(config::LlmConfig {
                provider: Some("lmstudio".into()),
                base_url: Some("http://localhost:1234".into()),
                model: Some("qwen".into()),
                ..Default::default()
            }),
        }));
        assert!(select_anthropic_in(
            &mut settings,
            config::AnthropicEvidence::Oauth
        ));
        let llm = llm_of(&settings);
        let local = llm
            .providers
            .iter()
            .find(|p| p.id == "local")
            .expect("local entry must survive the lift");
        assert_eq!(local.base_url.as_deref(), Some("http://localhost:1234"));
        assert_eq!(local.model.as_deref(), Some("qwen"));
        assert_eq!(
            llm.active.as_ref().unwrap().provider_id,
            config::ANTHROPIC_PROVIDER_ID
        );
    }

    #[test]
    fn select_anthropic_in_preserves_v1_pinned_anthropic_model() {
        let mut settings = settings_with(Some(config::ClaudeOverrides {
            env: None,
            settings: None,
            llm: Some(config::LlmConfig {
                provider: Some(config::ANTHROPIC_PROVIDER_ID.to_string()),
                model: Some("claude-opus-4-6".into()),
                ..Default::default()
            }),
        }));
        select_anthropic_in(&mut settings, config::AnthropicEvidence::Oauth);
        let llm = llm_of(&settings);
        assert_eq!(
            llm.effective_active_model().as_deref(),
            Some("claude-opus-4-6")
        );
    }

    #[test]
    fn select_anthropic_in_idempotent_when_already_anthropic() {
        let mut llm = config::LlmConfig {
            schema_version: Some(config::LLM_SCHEMA_VERSION),
            providers: vec![config::LlmProviderEntry {
                id: config::ANTHROPIC_PROVIDER_ID.to_string(),
                kind: config::LlmProviderKind::AnthropicOauth,
                base_url: None,
                model: None,
                has_api_key: false,
                context_tokens: None,
                has_custom_headers: false,
            }],
            active: None,
            ..Default::default()
        };
        assert!(
            llm.set_active_to_anthropic(),
            "first activation changes state"
        );
        config::migrate_llm(&mut llm, config::AnthropicEvidence::None);
        let mut settings = settings_with(Some(config::ClaudeOverrides {
            env: None,
            settings: None,
            llm: Some(llm),
        }));
        assert!(
            !select_anthropic_in(&mut settings, config::AnthropicEvidence::None),
            "already-active anthropic must not report a change"
        );
    }
}

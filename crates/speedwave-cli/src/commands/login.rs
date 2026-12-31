use speedwave_runtime::api::config;
use speedwave_runtime::api::consts;
use speedwave_runtime::api::harness::{self, HarnessPlugin, Interactive};
use speedwave_runtime::api::oauth_login::{relay_login_callback, RelayControls, RelayNotice};
use speedwave_runtime::api::runtime::LockedRuntime;
use speedwave_runtime::api::settings::{self, ProjectSettings};

use super::{integration, session};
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

pub(super) fn run(
    source: &str,
    project: ProjectContext,
    runtime: LockedRuntime,
) -> anyhow::Result<()> {
    let plugin = harness::plugin_for_login_source(source)
        .ok_or_else(|| anyhow::anyhow!("unknown sign-in source '{source}'"))?;
    if is_claude_code(plugin) {
        if let Err(e) = select_anthropic_after_login(&project.name) {
            err!(
                "Login failed: could not select Anthropic: {}",
                redact_err(&e)
            );
            std::process::exit(1);
        }
    }
    let mut started = harness_container_for_login(plugin, &project, &runtime)?;

    err!("{}", instructions_for(plugin));
    let interactive = Interactive::login(plugin);
    let controls = RelayControls {
        paste: &integration::paste_receiver,
        notify: &|notice| err!("{}", relay_notice(&notice)),
    };
    let status_result =
        relay_login_callback(plugin, &runtime, &started.container_name, controls, || {
            let terminal = cli_logger::hand_over_terminal();
            let status = interactive.run(&runtime, &started.container_name);
            terminal_restore::sanitize_host_terminal();
            drop(terminal);
            status
        });
    session::reap_instance(&interactive, &runtime, &started.container_name);
    started.release_detector_at_exit();
    let status = status_result?;
    std::process::exit(
        status
            .code()
            .unwrap_or(if status.success() { 0 } else { 1 }),
    )
}

fn is_claude_code(plugin: &HarnessPlugin) -> bool {
    plugin.manifest().slug == harness::claude_code().manifest().slug
}

fn harness_container_for_login(
    plugin: &HarnessPlugin,
    project: &ProjectContext,
    runtime: &LockedRuntime,
) -> anyhow::Result<session::Started> {
    if !is_claude_code(plugin) {
        anyhow::bail!(
            "the harness container of {} cannot be started yet",
            plugin.manifest().name
        );
    }
    session::bring_up(project, runtime)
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

fn instructions_for(plugin: &HarnessPlugin) -> String {
    if is_claude_code(plugin) {
        login_instructions()
    } else {
        callback_login_instructions(&plugin.manifest().name)
    }
}

fn callback_login_instructions(harness_name: &str) -> String {
    framed(&[
        format!("{harness_name} sign-in"),
        String::new(),
        "1. Open the link printed below and sign in.".to_string(),
        "2. The browser returns to this computer and Speedwave passes".to_string(),
        "   the sign-in on to the container.".to_string(),
        "3. Close this terminal when sign-in is done.".to_string(),
    ])
}

fn relay_notice(notice: &RelayNotice) -> String {
    match notice {
        RelayNotice::PortBusy {
            port,
            can_paste: true,
        } => format!(
            "Port {port} is already in use, so the browser cannot return to Speedwave by itself. Finish the sign-in in the browser, then paste the address the browser ends on and press Enter."
        ),
        RelayNotice::PortBusy {
            port,
            can_paste: false,
        } => format!(
            "Port {port} is already in use, so the sign-in cannot reach the container. Close the program that uses port {port} and run the command again."
        ),
        RelayNotice::PastedAddressRejected(reason) => reason.clone(),
        RelayNotice::Delivered => "The sign-in was passed on to the container.".to_string(),
        RelayNotice::DeliveryFailed => {
            "The sign-in could not be passed on to the container. Try the sign-in again."
                .to_string()
        }
        RelayNotice::TimedOut => {
            "No sign-in came back in time. Run the command again to sign in.".to_string()
        }
    }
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

    fn project_context() -> ProjectContext {
        ProjectContext {
            name: "proj".to_string(),
            dir: std::path::PathBuf::from("."),
            cli_file_drop: false,
        }
    }

    #[test]
    fn a_harness_other_than_claude_code_has_no_container_yet() {
        use speedwave_runtime::api::runtime::mock_runtime::MockRuntimeBuilder;
        let (runtime, _handles) = MockRuntimeBuilder::new().build();
        let plugin = harness::plugin_for_login_source("chatgpt").unwrap();
        let error = harness_container_for_login(plugin, &project_context(), &runtime)
            .err()
            .unwrap();
        assert_eq!(
            error.to_string(),
            "the harness container of Codex cannot be started yet"
        );
    }

    #[test]
    fn the_sources_resolve_to_their_harness() {
        let anthropic = harness::plugin_for_login_source("anthropic").unwrap();
        assert!(is_claude_code(anthropic));
        let chatgpt = harness::plugin_for_login_source("chatgpt").unwrap();
        assert!(!is_claude_code(chatgpt));
    }

    #[test]
    fn the_chatgpt_instructions_name_the_harness() {
        assert!(instructions_for(harness::codex()).contains("Codex sign-in"));
    }

    #[test]
    fn every_relay_notice_has_a_text_without_the_pasted_value() {
        let notices = [
            RelayNotice::PortBusy {
                port: 1455,
                can_paste: true,
            },
            RelayNotice::PortBusy {
                port: 1455,
                can_paste: false,
            },
            RelayNotice::Delivered,
            RelayNotice::DeliveryFailed,
            RelayNotice::TimedOut,
        ];
        for notice in &notices {
            assert!(!relay_notice(notice).is_empty());
        }
        assert!(relay_notice(&notices[0]).contains("1455"));
    }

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

#![expect(clippy::unwrap_used, reason = "test assertions may unwrap freely")]

use super::*;
use speedwave_harness_protocol::{decode_adapter_line, TurnOrigin};

#[test]
fn the_container_layout_is_the_documented_one() {
    let config = Config::for_container(PathBuf::from("/home/speedwave"), "");

    assert_eq!(config.project_dir, Path::new("/workspace"));
    assert_eq!(config.resources_dir, Path::new("/speedwave/resources"));
    assert!(config.plugin_dirs.is_empty());
    assert_eq!(config.claude_binary, Path::new(CLAUDE_BINARY));
}

#[test]
fn plugin_directories_are_sorted_by_slug_and_the_last_slug_comes_first() {
    let config = Config::for_container(PathBuf::from("/h"), "alpha, zeta,beta");

    assert_eq!(
        config.plugin_dirs,
        vec![
            PathBuf::from("/speedwave/plugins/zeta"),
            PathBuf::from("/speedwave/plugins/beta"),
            PathBuf::from("/speedwave/plugins/alpha"),
        ]
    );
}

#[test]
fn a_plugin_slug_that_is_not_a_valid_slug_is_ignored() {
    let config = Config::for_container(
        PathBuf::from("/h"),
        "ok,../escape,Upper,1digit,,a/b,ok,with space",
    );

    assert_eq!(
        config.plugin_dirs,
        vec![PathBuf::from("/speedwave/plugins/ok")]
    );
}

#[test]
fn a_plugin_slug_of_sixty_five_characters_is_ignored() {
    let long = format!("a{}", "b".repeat(64));
    let fits = format!("a{}", "b".repeat(63));

    let config = Config::for_container(PathBuf::from("/h"), &format!("{long},{fits}"));

    assert_eq!(config.plugin_dirs.len(), 1);
    assert!(config.plugin_dirs[0].ends_with(&fits));
}

fn adapter() -> Adapter<Vec<u8>> {
    let (events, _inbox) = mpsc::channel();
    Adapter::new(
        Config::for_container(PathBuf::from("/h"), ""),
        Vec::new(),
        events,
    )
}

fn unsendable() -> AdapterMessage {
    AdapterMessage::ToolResult {
        tool_id: "t".repeat(300),
        content: String::new(),
        is_error: false,
    }
}

fn sent(adapter: &Adapter<Vec<u8>>) -> Vec<AdapterMessage> {
    String::from_utf8(adapter.out.clone())
        .unwrap()
        .lines()
        .map(|line| decode_adapter_line(line).unwrap())
        .collect()
}

#[test]
fn a_rejected_message_while_no_turn_is_open_is_reported_without_ending_a_turn() {
    let mut adapter = adapter();

    adapter.send(&unsendable()).unwrap();

    assert!(matches!(
        sent(&adapter).as_slice(),
        [AdapterMessage::Error {
            turn_ended: false,
            ..
        }]
    ));
}

#[test]
fn a_rejected_message_in_a_turn_the_harness_started_ends_that_turn_once() {
    let mut adapter = adapter();
    adapter
        .send(&AdapterMessage::TurnStarted {
            origin: TurnOrigin::Scheduled,
        })
        .unwrap();

    adapter.send(&unsendable()).unwrap();
    adapter.send(&unsendable()).unwrap();

    let ended: Vec<bool> = sent(&adapter)
        .into_iter()
        .filter_map(|m| match m {
            AdapterMessage::Error { turn_ended, .. } => Some(turn_ended),
            _ => None,
        })
        .collect();
    assert_eq!(ended, vec![true, false]);
}

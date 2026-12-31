use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use speedwave_llm_config::ConversationPair;

const OPEN_CARDS_FILE: &str = "open-cards.json";

/// One open chat card as Desktop saved it; the id and the project are opaque to this module.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct OpenCard {
    /// Id of the card, in the format its owner chose.
    pub card_id: String,
    /// Project the card belongs to.
    pub project: String,
    /// Session the card shows; `None` for a card that has no conversation yet.
    #[serde(default)]
    pub session_id: Option<String>,
    /// Whether a turn was running when the entry was written.
    #[serde(default)]
    pub turn_in_progress: bool,
    /// Pair the conversation runs on; `None` for a card that follows the default pair of the project.
    #[serde(default, deserialize_with = "valid_pair")]
    pub pair: Option<ConversationPair>,
}

/// The open cards in the order they are shown, plus the one in view.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct OpenCards {
    /// Cards in display order.
    #[serde(default)]
    pub cards: Vec<OpenCard>,
    /// Id of the card in view.
    #[serde(default)]
    pub active_card_id: Option<String>,
}

/// Reads the saved open cards; a missing, unreadable or malformed file gives no cards.
pub fn read_open_cards(data_dir: &Path) -> OpenCards {
    let read = speedwave_fs::read_regular_file_no_follow(&open_cards_path(data_dir));
    let saved = read.unwrap_or_else(|e| {
        log::warn!("open cards file not read: {e}");
        None
    });
    saved
        .and_then(|text| {
            serde_json::from_str(&text)
                .map_err(|e| log::warn!("open cards file not parsed: {:?}", e.classify()))
                .ok()
        })
        .unwrap_or_default()
}

/// Replaces the saved open cards atomically; the file is readable by its owner only.
pub fn write_open_cards(data_dir: &Path, cards: &OpenCards) -> anyhow::Result<()> {
    let text = serde_json::to_string(cards)?;
    speedwave_fs::write_restricted_file_atomic(&open_cards_path(data_dir), &text)
}

fn valid_pair<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<ConversationPair>, D::Error> {
    let stored = Option::<serde_json::Value>::deserialize(deserializer)?;
    let pair = stored.map(|value| {
        serde_json::from_value::<ConversationPair>(value)
            .ok()
            .filter(ConversationPair::is_well_formed)
    });
    if pair == Some(None) {
        log::warn!("dropped the invalid pair of an open card");
    }
    Ok(pair.flatten())
}

fn open_cards_path(data_dir: &Path) -> PathBuf {
    data_dir.join(OPEN_CARDS_FILE)
}

#[cfg(test)]
#[expect(
    clippy::unwrap_used,
    reason = "test code: panics on failure are acceptable assertions"
)]
mod tests {
    use super::*;

    fn card(id: &str, session: Option<&str>, turn: bool) -> OpenCard {
        OpenCard {
            card_id: id.to_string(),
            project: "acme".to_string(),
            session_id: session.map(str::to_string),
            turn_in_progress: turn,
            pair: None,
        }
    }

    fn card_for(id: &str, project: &str) -> OpenCard {
        OpenCard {
            card_id: id.to_string(),
            project: project.to_string(),
            ..OpenCard::default()
        }
    }

    #[test]
    fn saved_cards_are_read_back_in_order_with_the_active_card() {
        let dir = tempfile::tempdir().unwrap();
        let saved = OpenCards {
            cards: vec![
                card("c", Some("550e8400-e29b-41d4-a716-446655440000"), true),
                card("a", None, false),
                card("b", Some("6ba7b810-9dad-11d1-80b4-00c04fd430c8"), false),
            ],
            active_card_id: Some("a".to_string()),
        };

        write_open_cards(dir.path(), &saved).unwrap();

        assert_eq!(read_open_cards(dir.path()), saved);
    }

    fn read_with_pair(pair: &str) -> OpenCards {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join(OPEN_CARDS_FILE),
            format!(r#"{{"cards":[{{"card_id":"a","project":"p","pair":{pair}}}]}}"#),
        )
        .unwrap();
        read_open_cards(dir.path())
    }

    #[test]
    fn a_card_comes_back_with_the_pair_of_its_conversation() {
        let dir = tempfile::tempdir().unwrap();
        let pair: ConversationPair = serde_json::from_str(
            r#"{"harness":"claude-code","model":"vendor/x","configuration_id":"openrouter","context_tokens":8192}"#,
        )
        .unwrap();
        let saved = OpenCards {
            cards: vec![OpenCard {
                pair: Some(pair),
                ..card_for("a", "p")
            }],
            active_card_id: None,
        };

        write_open_cards(dir.path(), &saved).unwrap();

        assert_eq!(read_open_cards(dir.path()), saved);
    }

    #[test]
    fn an_invalid_pair_is_dropped_and_its_card_stays() {
        for pair in [
            "null",
            "7",
            r#"{"harness":"claude-code"}"#,
            r#"{"harness":"","configuration_id":"openrouter"}"#,
            r#"{"harness":"claude-code","configuration_id":"openrouter","model":"--flag"}"#,
            r#"{"harness":"claude-code","configuration_id":"openrouter","context_tokens":-1}"#,
        ] {
            assert_eq!(
                read_with_pair(pair).cards,
                vec![card_for("a", "p")],
                "{pair}"
            );
        }
    }

    #[test]
    fn a_missing_file_gives_no_cards() {
        let dir = tempfile::tempdir().unwrap();

        assert_eq!(read_open_cards(dir.path()), OpenCards::default());
    }

    #[test]
    fn a_malformed_file_gives_no_cards() {
        let dir = tempfile::tempdir().unwrap();
        for content in [
            "",
            "not json",
            "[1, 2]",
            "{\"cards\": [{\"project\": \"p\"}]}",
        ] {
            std::fs::write(dir.path().join(OPEN_CARDS_FILE), content).unwrap();

            assert_eq!(
                read_open_cards(dir.path()),
                OpenCards::default(),
                "{content}"
            );
        }
    }

    #[test]
    fn fields_added_later_and_fields_left_out_are_tolerated() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join(OPEN_CARDS_FILE),
            r#"{"cards":[{"card_id":"a","project":"p","later":{"x":1}}],"extra":true}"#,
        )
        .unwrap();

        let read = read_open_cards(dir.path());

        assert_eq!(read.cards, vec![card_for("a", "p")]);
        assert_eq!(read.active_card_id, None);
    }

    #[test]
    fn writing_no_cards_replaces_the_saved_ones() {
        let dir = tempfile::tempdir().unwrap();
        let saved = OpenCards {
            cards: vec![card("a", None, false)],
            active_card_id: Some("a".to_string()),
        };
        write_open_cards(dir.path(), &saved).unwrap();

        write_open_cards(dir.path(), &OpenCards::default()).unwrap();

        assert_eq!(read_open_cards(dir.path()), OpenCards::default());
    }

    #[cfg(unix)]
    #[test]
    fn the_file_is_readable_by_its_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();

        write_open_cards(dir.path(), &OpenCards::default()).unwrap();

        let mode = std::fs::metadata(dir.path().join(OPEN_CARDS_FILE))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o077, 0);
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_in_place_of_the_file_gives_no_cards() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("elsewhere");
        std::fs::write(&target, r#"{"cards":[{"card_id":"a","project":"p"}]}"#).unwrap();
        std::os::unix::fs::symlink(&target, dir.path().join(OPEN_CARDS_FILE)).unwrap();

        assert_eq!(read_open_cards(dir.path()), OpenCards::default());
    }
}

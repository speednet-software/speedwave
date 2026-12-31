use speedwave_runtime::api::chat::restorable_among;
use speedwave_runtime::api::consts::data_dir;
use speedwave_runtime::api::session::{read_open_cards, write_open_cards, OpenCards};

#[tauri::command]
pub(crate) async fn save_open_cards(open: OpenCards) -> Result<(), String> {
    tokio::task::spawn_blocking(move || write_open_cards(data_dir(), &open))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub(crate) async fn load_open_cards() -> Result<OpenCards, String> {
    tokio::task::spawn_blocking(|| {
        restorable_among(
            read_open_cards(data_dir()),
            speedwave_runtime::api::project::registered_project_names(),
        )
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;
    use speedwave_runtime::api::chat::restorable;
    use speedwave_runtime::api::resources::MAX_CHAT_TABS;
    use speedwave_runtime::api::session::OpenCard;

    const ID_A: &str = "550e8400-e29b-41d4-a716-446655440000";
    const ID_B: &str = "550e8400-e29b-41d4-a716-446655440001";
    const SESSION: &str = "6ba7b810-9dad-11d1-80b4-00c04fd430c8";

    fn card(id: &str, project: &str, session: Option<&str>) -> OpenCard {
        OpenCard {
            card_id: id.to_string(),
            project: project.to_string(),
            session_id: session.map(str::to_string),
            turn_in_progress: false,
        }
    }

    fn saved(cards: Vec<OpenCard>, active: &str) -> OpenCards {
        OpenCards {
            cards,
            active_card_id: Some(active.to_string()),
        }
    }

    fn restorable_in_acme(saved: OpenCards) -> OpenCards {
        restorable(saved, &["acme".to_string()])
    }

    fn ids(open: &OpenCards) -> Vec<&str> {
        open.cards.iter().map(|c| c.card_id.as_str()).collect()
    }

    #[test]
    fn valid_cards_keep_their_order_and_the_active_card() {
        let open = restorable_in_acme(saved(
            vec![card(ID_B, "acme", Some(SESSION)), card(ID_A, "acme", None)],
            ID_A,
        ));

        assert_eq!(ids(&open), vec![ID_B, ID_A]);
        assert_eq!(open.active_card_id.as_deref(), Some(ID_A));
    }

    #[test]
    fn a_card_with_an_invalid_session_id_is_skipped() {
        let open = restorable_in_acme(saved(
            vec![
                card(ID_A, "acme", Some("not-a-uuid")),
                card(ID_B, "acme", Some(SESSION)),
            ],
            ID_B,
        ));

        assert_eq!(ids(&open), vec![ID_B]);
    }

    #[test]
    fn a_card_with_an_invalid_card_id_or_project_is_skipped() {
        let open = restorable_in_acme(saved(
            vec![
                card("not-a-uuid", "acme", None),
                card(ID_A, "../escape", None),
                card(ID_B, "acme", None),
            ],
            ID_B,
        ));

        assert_eq!(ids(&open), vec![ID_B]);
    }

    #[test]
    fn the_active_card_is_dropped_with_its_card() {
        let open = restorable_in_acme(saved(
            vec![card(ID_A, "acme", Some("bad")), card(ID_B, "acme", None)],
            ID_A,
        ));

        assert_eq!(open.active_card_id, None);
    }

    #[test]
    fn a_card_of_a_registered_project_comes_back() {
        let open = restorable(
            saved(
                vec![card(ID_A, "acme", Some(SESSION)), card(ID_B, "resql", None)],
                ID_B,
            ),
            &["resql".to_string(), "acme".to_string()],
        );

        assert_eq!(ids(&open), vec![ID_A, ID_B]);
        assert_eq!(open.active_card_id.as_deref(), Some(ID_B));
    }

    #[test]
    fn a_card_of_an_unregistered_project_is_skipped() {
        let open = restorable_in_acme(saved(
            vec![
                card(ID_A, "removed", Some(SESSION)),
                card(ID_B, "acme", None),
            ],
            ID_B,
        ));

        assert_eq!(ids(&open), vec![ID_B]);
        assert_eq!(open.active_card_id.as_deref(), Some(ID_B));
    }

    #[test]
    fn the_active_card_of_an_unregistered_project_is_dropped_with_its_card() {
        let open = restorable_in_acme(saved(
            vec![card(ID_A, "removed", None), card(ID_B, "acme", None)],
            ID_A,
        ));

        assert_eq!(ids(&open), vec![ID_B]);
        assert_eq!(open.active_card_id, None);
    }

    #[test]
    fn no_card_comes_back_while_no_project_is_registered() {
        let open = restorable(saved(vec![card(ID_A, "acme", None)], ID_A), &[]);

        assert!(open.cards.is_empty());
        assert_eq!(open.active_card_id, None);
    }

    #[test]
    fn the_saved_cards_come_back_for_a_readable_project_list() {
        let open = restorable_among(
            saved(vec![card(ID_A, "acme", None)], ID_A),
            Ok(vec!["acme".to_string()]),
        );

        assert_eq!(open.map(|open| open.cards.len()), Ok(1));
    }

    #[test]
    fn an_unreadable_project_list_is_an_error_and_not_an_empty_card_list() {
        let open = restorable_among(
            saved(vec![card(ID_A, "acme", None)], ID_A),
            Err(anyhow::anyhow!("settings.json is not valid JSON")),
        );

        assert_eq!(
            open.map(|open| open.cards.len()),
            Err(
                "the registered projects could not be read: settings.json is not valid JSON"
                    .to_string()
            )
        );
    }

    #[test]
    fn no_more_cards_than_the_tab_limit_come_back() {
        let cards = (0..=MAX_CHAT_TABS)
            .map(|i| card(&format!("550e8400-e29b-41d4-a716-{i:012}"), "acme", None))
            .collect();

        let open = restorable_in_acme(saved(cards, ID_A));

        assert_eq!(open.cards.len(), MAX_CHAT_TABS as usize);
    }

    #[test]
    fn open_cards_match_the_ts_mirror() {
        use crate::ts_mirror::{rust_fields, ts_interface_fields};
        let ts = include_str!("../../src/src/app/models/chat-cards.ts");

        assert_eq!(
            rust_fields(&OpenCards::default()),
            ts_interface_fields(ts, "OpenCards")
        );
        assert_eq!(
            rust_fields(&card(ID_A, "acme", None)),
            ts_interface_fields(ts, "OpenCard")
        );
    }
}

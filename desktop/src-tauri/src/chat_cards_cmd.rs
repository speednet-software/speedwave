use speedwave_runtime::api::consts::data_dir;
use speedwave_runtime::api::resources::MAX_CHAT_TABS;
use speedwave_runtime::api::session::{
    is_session_id, read_open_cards, write_open_cards, OpenCard, OpenCards,
};

#[tauri::command]
pub(crate) async fn save_open_cards(open: OpenCards) -> Result<(), String> {
    tokio::task::spawn_blocking(move || write_open_cards(data_dir(), &open))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub(crate) async fn load_open_cards() -> Result<OpenCards, String> {
    tokio::task::spawn_blocking(|| restorable(read_open_cards(data_dir())))
        .await
        .map_err(|e| e.to_string())
}

pub(crate) async fn close_all_cards() {
    let written =
        tokio::task::spawn_blocking(|| write_open_cards(data_dir(), &OpenCards::default())).await;
    match written {
        Ok(Ok(())) => {}
        Ok(Err(e)) => log::warn!("the saved chat cards were not cleared: {e}"),
        Err(e) => log::warn!("clearing the saved chat cards did not finish: {e}"),
    }
}

fn restorable(saved: OpenCards) -> OpenCards {
    let total = saved.cards.len();
    let cards: Vec<OpenCard> = saved
        .cards
        .into_iter()
        .filter(is_restorable)
        .take(MAX_CHAT_TABS as usize)
        .collect();
    if cards.len() < total {
        log::warn!(
            "skipped {} of {total} saved chat cards",
            total - cards.len()
        );
    }
    let active_card_id = saved
        .active_card_id
        .filter(|id| cards.iter().any(|card| &card.card_id == id));
    OpenCards {
        cards,
        active_card_id,
    }
}

fn is_restorable(card: &OpenCard) -> bool {
    crate::chat_registry::validate_tab_id(&card.card_id).is_ok()
        && crate::types::check_project(&card.project).is_ok()
        && card.session_id.as_deref().is_none_or(is_session_id)
}

#[cfg(test)]
mod tests {
    use super::*;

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

    fn ids(open: &OpenCards) -> Vec<&str> {
        open.cards.iter().map(|c| c.card_id.as_str()).collect()
    }

    #[test]
    fn valid_cards_keep_their_order_and_the_active_card() {
        let open = restorable(saved(
            vec![card(ID_B, "acme", Some(SESSION)), card(ID_A, "acme", None)],
            ID_A,
        ));

        assert_eq!(ids(&open), vec![ID_B, ID_A]);
        assert_eq!(open.active_card_id.as_deref(), Some(ID_A));
    }

    #[test]
    fn a_card_with_an_invalid_session_id_is_skipped() {
        let open = restorable(saved(
            vec![
                card(ID_A, "acme", Some("\u{1b}]0;x\u{7}")),
                card(ID_B, "acme", Some(SESSION)),
            ],
            ID_B,
        ));

        assert_eq!(ids(&open), vec![ID_B]);
    }

    #[test]
    fn a_card_with_an_invalid_card_id_or_project_is_skipped() {
        let open = restorable(saved(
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
        let open = restorable(saved(
            vec![card(ID_A, "acme", Some("bad")), card(ID_B, "acme", None)],
            ID_A,
        ));

        assert_eq!(open.active_card_id, None);
    }

    #[test]
    fn no_more_cards_than_the_tab_limit_come_back() {
        let cards = (0..=MAX_CHAT_TABS)
            .map(|i| card(&format!("550e8400-e29b-41d4-a716-{i:012}"), "acme", None))
            .collect();

        let open = restorable(saved(cards, ID_A));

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

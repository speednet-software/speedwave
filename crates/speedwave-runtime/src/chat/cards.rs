use std::path::Path;

use crate::resources::MAX_CHAT_TABS;
use crate::session::{is_session_id, read_open_cards, OpenCard, OpenCards};

/// Keeps the saved cards that are valid, belong to a registered project and fit the tab limit.
pub fn restorable(saved: OpenCards, registered: &[String]) -> OpenCards {
    let total = saved.cards.len();
    let cards: Vec<OpenCard> = saved
        .cards
        .into_iter()
        .filter(|card| is_restorable(card) && registered.contains(&card.project))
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

/// Filters the saved cards by the registered projects; an unreadable project list is an error.
pub fn restorable_among(
    saved: OpenCards,
    registered: anyhow::Result<Vec<String>>,
) -> Result<OpenCards, String> {
    registered
        .map(|registered| restorable(saved, &registered))
        .map_err(|e| format!("the registered projects could not be read: {e}"))
}

pub(crate) fn read_restorable(data_dir: &Path) -> Result<OpenCards, String> {
    let saved = read_open_cards(data_dir);
    if saved.cards.is_empty() {
        Ok(saved)
    } else {
        restorable_among(saved, crate::project::registered_project_names())
    }
}

fn is_restorable(card: &OpenCard) -> bool {
    crate::chat::validate_tab_id(&card.card_id).is_ok()
        && crate::validation::validate_project_name(&card.project).is_ok()
        && card.session_id.as_deref().is_none_or(is_session_id)
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "test assertions may unwrap freely")]
mod tests {
    use super::*;

    const ID: &str = "550e8400-e29b-41d4-a716-446655440000";

    fn saved_card(project: &str) -> OpenCards {
        OpenCards {
            cards: vec![OpenCard {
                card_id: ID.to_string(),
                project: project.to_string(),
                ..OpenCard::default()
            }],
            active_card_id: Some(ID.to_string()),
        }
    }

    #[test]
    fn a_card_of_a_registered_project_stays_active() {
        let open = restorable(saved_card("acme"), &["acme".to_string()]);

        assert_eq!(open, saved_card("acme"));
    }

    #[test]
    fn a_card_of_an_unregistered_project_is_dropped_with_the_active_mark() {
        let open = restorable(saved_card("gone"), &["acme".to_string()]);

        assert_eq!(open, OpenCards::default());
    }

    #[test]
    fn a_missing_file_gives_no_cards_without_reading_the_projects() {
        let dir = tempfile::tempdir().unwrap();

        assert_eq!(read_restorable(dir.path()).unwrap(), OpenCards::default());
    }
}

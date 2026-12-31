use std::path::Path;

use crate::chat::chat_registry::{validate_tab_id, MSG_TAB_LIMIT_REACHED};
use crate::chat::session::{ends_turn, StreamChunk};
use crate::resources::MAX_CHAT_TABS;
use crate::session::{is_session_id, read_open_cards, OpenCard, OpenCards};

const MSG_UNKNOWN_CARD: &str = "unknown chat card";
const MSG_TOO_MANY_CARD_IDS: &str = "more card ids than open cards";
const MSG_REPEATED_CARD_ID: &str = "a card id is listed twice";

fn restorable(saved: OpenCards, registered: &[String]) -> OpenCards {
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

pub(crate) fn load_cards(data_dir: &Path) -> OpenCards {
    load_cards_among(data_dir, crate::project::registered_project_names)
}

fn load_cards_among(
    data_dir: &Path,
    registered: impl FnOnce() -> anyhow::Result<Vec<String>>,
) -> OpenCards {
    let saved = read_open_cards(data_dir);
    if saved.cards.is_empty() {
        return saved;
    }
    let registered = registered().unwrap_or_else(|e| {
        log::warn!("saved chat cards kept without the project check: {e}");
        saved
            .cards
            .iter()
            .map(|card| card.project.clone())
            .collect()
    });
    restorable(saved, &registered)
}

pub(crate) fn open_card(open: &mut OpenCards, tab_id: &str, project: &str) -> Result<bool, String> {
    validate_tab_id(tab_id)?;
    crate::validation::validate_project_name(project).map_err(|e| e.to_string())?;
    let position = open.cards.iter().position(|card| card.card_id == tab_id);
    if position.is_some_and(|at| open.cards[at].project == project) {
        return Ok(false);
    }
    if position.is_none() && open.cards.len() >= MAX_CHAT_TABS as usize {
        return Err(MSG_TAB_LIMIT_REACHED.to_string());
    }
    let card = OpenCard {
        card_id: tab_id.to_string(),
        project: project.to_string(),
        ..OpenCard::default()
    };
    match position {
        Some(at) => open.cards[at] = card,
        None => open.cards.push(card),
    }
    Ok(true)
}

pub(crate) fn set_active_card(open: &mut OpenCards, tab_id: &str) -> Result<bool, String> {
    if !open.cards.iter().any(|card| card.card_id == tab_id) {
        return Err(MSG_UNKNOWN_CARD.to_string());
    }
    let changed = open.active_card_id.as_deref() != Some(tab_id);
    if changed {
        open.active_card_id = Some(tab_id.to_string());
    }
    Ok(changed)
}

pub(crate) fn reorder_cards(open: &mut OpenCards, order: &[String]) -> Result<bool, String> {
    let rejected = if order.len() > open.cards.len() {
        Some(MSG_TOO_MANY_CARD_IDS)
    } else {
        order.iter().enumerate().find_map(|(at, id)| {
            if !open.cards.iter().any(|card| card.card_id == *id) {
                Some(MSG_UNKNOWN_CARD)
            } else if order[..at].contains(id) {
                Some(MSG_REPEATED_CARD_ID)
            } else {
                None
            }
        })
    };
    if let Some(message) = rejected {
        return Err(message.to_string());
    }
    let rank = |card: &OpenCard| {
        order
            .iter()
            .position(|id| *id == card.card_id)
            .unwrap_or(usize::MAX)
    };
    let before: Vec<String> = open.cards.iter().map(|card| card.card_id.clone()).collect();
    open.cards.sort_by_key(rank);
    Ok(open
        .cards
        .iter()
        .map(|card| &card.card_id)
        .ne(before.iter()))
}

pub(crate) fn remove_card(open: &mut OpenCards, tab_id: &str) -> bool {
    remove_cards_where(open, |card| card.card_id == tab_id)
}

pub(crate) fn remove_project_cards(open: &mut OpenCards, project: &str) -> bool {
    remove_cards_where(open, |card| card.project == project)
}

fn remove_cards_where(open: &mut OpenCards, gone: impl Fn(&OpenCard) -> bool) -> bool {
    let before = open.cards.len();
    open.cards.retain(|card| !gone(card));
    let active_gone = open
        .active_card_id
        .as_ref()
        .is_some_and(|id| !open.cards.iter().any(|card| &card.card_id == id));
    if active_gone {
        open.active_card_id = None;
    }
    open.cards.len() < before
}

pub(crate) struct CardUpdate {
    session_id: Option<Option<String>>,
    turn_in_progress: Option<bool>,
}

impl CardUpdate {
    pub(crate) fn from_chunk(chunk: &StreamChunk) -> Option<Self> {
        let session_id = match chunk {
            StreamChunk::SystemInit {
                session_id: Some(id),
                ..
            }
            | StreamChunk::Result { session_id: id, .. }
                if is_session_id(id) =>
            {
                Some(Some(id.clone()))
            }
            _ => None,
        };
        let turn_in_progress = if matches!(chunk, StreamChunk::TurnStarted { .. }) {
            Some(true)
        } else {
            ends_turn(chunk).then_some(false)
        };
        (session_id.is_some() || turn_in_progress.is_some()).then_some(Self {
            session_id,
            turn_in_progress,
        })
    }

    pub(crate) fn session_started(resumed: Option<&str>) -> Self {
        Self {
            session_id: Some(resumed.map(str::to_string)),
            turn_in_progress: Some(false),
        }
    }

    pub(crate) fn apply(&self, open: &mut OpenCards, tab_id: &str) -> bool {
        let Some(card) = open.cards.iter_mut().find(|card| card.card_id == tab_id) else {
            return false;
        };
        let session_changed = self
            .session_id
            .as_ref()
            .is_some_and(|session_id| *session_id != card.session_id);
        let turn_changed = self
            .turn_in_progress
            .is_some_and(|turn| turn != card.turn_in_progress);
        if let Some(session_id) = &self.session_id {
            card.session_id.clone_from(session_id);
        }
        if let Some(turn) = self.turn_in_progress {
            card.turn_in_progress = turn;
        }
        session_changed || turn_changed
    }
}

fn is_restorable(card: &OpenCard) -> bool {
    validate_tab_id(&card.card_id).is_ok()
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

        assert_eq!(load_cards(dir.path()), OpenCards::default());
    }

    const ID_B: &str = "550e8400-e29b-41d4-a716-446655440001";
    const SESSION: &str = "6ba7b810-9dad-11d1-80b4-00c04fd430c8";
    const SESSION_B: &str = "6ba7b811-9dad-11d1-80b4-00c04fd430c8";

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
            vec![card(ID_B, "acme", Some(SESSION)), card(ID, "acme", None)],
            ID,
        ));

        assert_eq!(ids(&open), vec![ID_B, ID]);
        assert_eq!(open.active_card_id.as_deref(), Some(ID));
    }

    #[test]
    fn a_card_with_an_invalid_session_id_is_skipped() {
        let open = restorable_in_acme(saved(
            vec![
                card(ID, "acme", Some("not-a-uuid")),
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
                card(ID, "../escape", None),
                card(ID_B, "acme", None),
            ],
            ID_B,
        ));

        assert_eq!(ids(&open), vec![ID_B]);
    }

    #[test]
    fn the_active_card_is_dropped_with_its_card() {
        let open = restorable_in_acme(saved(
            vec![card(ID, "acme", Some("bad")), card(ID_B, "acme", None)],
            ID,
        ));

        assert_eq!(open.active_card_id, None);
    }

    #[test]
    fn a_card_of_a_registered_project_comes_back() {
        let open = restorable(
            saved(
                vec![card(ID, "acme", Some(SESSION)), card(ID_B, "resql", None)],
                ID_B,
            ),
            &["resql".to_string(), "acme".to_string()],
        );

        assert_eq!(ids(&open), vec![ID, ID_B]);
        assert_eq!(open.active_card_id.as_deref(), Some(ID_B));
    }

    #[test]
    fn a_card_of_an_unregistered_project_is_skipped() {
        let open = restorable_in_acme(saved(
            vec![card(ID, "removed", Some(SESSION)), card(ID_B, "acme", None)],
            ID_B,
        ));

        assert_eq!(ids(&open), vec![ID_B]);
        assert_eq!(open.active_card_id.as_deref(), Some(ID_B));
    }

    #[test]
    fn the_active_card_of_an_unregistered_project_is_dropped_with_its_card() {
        let open = restorable_in_acme(saved(
            vec![card(ID, "removed", None), card(ID_B, "acme", None)],
            ID,
        ));

        assert_eq!(ids(&open), vec![ID_B]);
        assert_eq!(open.active_card_id, None);
    }

    #[test]
    fn no_card_comes_back_while_no_project_is_registered() {
        let open = restorable(saved(vec![card(ID, "acme", None)], ID), &[]);

        assert!(open.cards.is_empty());
        assert_eq!(open.active_card_id, None);
    }

    #[test]
    fn no_more_cards_than_the_tab_limit_come_back() {
        let cards = (0..=MAX_CHAT_TABS)
            .map(|i| card(&format!("550e8400-e29b-41d4-a716-{i:012}"), "acme", None))
            .collect();

        let open = restorable_in_acme(saved(cards, ID));

        assert_eq!(open.cards.len(), MAX_CHAT_TABS as usize);
    }

    #[test]
    fn opening_a_card_appends_it_and_repeating_it_changes_nothing() {
        let mut open = OpenCards::default();

        assert_eq!(open_card(&mut open, ID, "acme"), Ok(true));
        assert_eq!(open_card(&mut open, ID, "acme"), Ok(false));

        assert_eq!(open.cards, vec![card(ID, "acme", None)]);
    }

    #[test]
    fn opening_a_card_in_another_project_replaces_the_card_in_place() {
        let mut open = saved(
            vec![card(ID, "acme", Some(SESSION)), card(ID_B, "acme", None)],
            ID,
        );

        assert_eq!(open_card(&mut open, ID, "resql"), Ok(true));

        assert_eq!(
            open.cards,
            vec![card(ID, "resql", None), card(ID_B, "acme", None)]
        );
    }

    #[test]
    fn a_card_over_the_tab_limit_is_refused_and_a_known_one_is_not() {
        let mut open = OpenCards::default();
        for i in 0..MAX_CHAT_TABS {
            open_card(
                &mut open,
                &format!("550e8400-e29b-41d4-a716-{i:012}"),
                "acme",
            )
            .unwrap();
        }

        assert_eq!(
            open_card(&mut open, ID, "acme"),
            Err("tab limit reached".to_string())
        );
        assert_eq!(
            open_card(&mut open, "550e8400-e29b-41d4-a716-000000000000", "acme"),
            Ok(false)
        );
    }

    #[test]
    fn a_card_with_an_invalid_id_or_project_is_not_opened() {
        let mut open = OpenCards::default();

        assert!(open_card(&mut open, "../x", "acme").is_err());
        assert!(open_card(&mut open, ID, "../x").is_err());
        assert!(open.cards.is_empty());
    }

    #[test]
    fn only_a_card_on_the_list_becomes_active() {
        let mut open = saved(vec![card(ID, "acme", None)], ID);

        assert_eq!(
            set_active_card(&mut open, ID_B),
            Err("unknown chat card".to_string())
        );
        assert_eq!(set_active_card(&mut open, ID), Ok(false));
        open.cards.push(card(ID_B, "acme", None));
        assert_eq!(set_active_card(&mut open, ID_B), Ok(true));
        assert_eq!(open.active_card_id.as_deref(), Some(ID_B));
    }

    const ID_C: &str = "550e8400-e29b-41d4-a716-446655440002";

    fn order(ids: &[&str]) -> Vec<String> {
        ids.iter().map(|id| id.to_string()).collect()
    }

    fn three_cards() -> OpenCards {
        saved(
            vec![
                card(ID, "acme", Some(SESSION)),
                card(ID_B, "acme", None),
                card(ID_C, "resql", None),
            ],
            ID_B,
        )
    }

    #[test]
    fn reordering_puts_the_cards_in_the_listed_order_and_keeps_the_active_card() {
        let mut open = three_cards();

        assert_eq!(
            reorder_cards(&mut open, &order(&[ID_C, ID, ID_B])),
            Ok(true)
        );

        assert_eq!(ids(&open), vec![ID_C, ID, ID_B]);
        assert_eq!(open.active_card_id.as_deref(), Some(ID_B));
        assert_eq!(open.cards[1], card(ID, "acme", Some(SESSION)));
    }

    #[test]
    fn reordering_to_the_current_order_changes_nothing() {
        let mut open = three_cards();

        assert_eq!(
            reorder_cards(&mut open, &order(&[ID, ID_B, ID_C])),
            Ok(false)
        );

        assert_eq!(open, three_cards());
    }

    #[test]
    fn reordering_rejects_a_list_longer_than_the_open_cards() {
        let mut open = three_cards();

        let err = reorder_cards(&mut open, &order(&[ID_C, ID, ID_B, ID_C])).unwrap_err();

        assert_eq!(err, MSG_TOO_MANY_CARD_IDS);
        assert_eq!(open, three_cards());
    }

    #[test]
    fn reordering_rejects_an_id_that_is_not_an_open_card() {
        let mut open = three_cards();

        let err = reorder_cards(
            &mut open,
            &order(&[ID_C, "550e8400-e29b-41d4-a716-4466554400ff"]),
        )
        .unwrap_err();

        assert_eq!(err, MSG_UNKNOWN_CARD);
        assert_eq!(open, three_cards());
    }

    #[test]
    fn reordering_rejects_an_id_listed_twice() {
        let mut open = three_cards();

        let err = reorder_cards(&mut open, &order(&[ID_C, ID_B, ID_C])).unwrap_err();

        assert_eq!(err, MSG_REPEATED_CARD_ID);
        assert_eq!(open, three_cards());
    }

    #[test]
    fn reordering_keeps_cards_missing_from_the_list_after_the_listed_ones_in_their_order() {
        let mut open = three_cards();

        assert_eq!(reorder_cards(&mut open, &order(&[ID_C])), Ok(true));

        assert_eq!(ids(&open), vec![ID_C, ID, ID_B]);
    }

    #[test]
    fn reordering_with_an_empty_list_changes_nothing() {
        let mut open = three_cards();

        assert_eq!(reorder_cards(&mut open, &[]), Ok(false));

        assert_eq!(open, three_cards());
    }

    #[test]
    fn removing_the_active_card_clears_the_active_mark() {
        let mut open = saved(vec![card(ID, "acme", None), card(ID_B, "acme", None)], ID);

        assert!(!remove_card(
            &mut open,
            "550e8400-e29b-41d4-a716-446655440002"
        ));
        assert!(remove_card(&mut open, ID));

        assert_eq!(ids(&open), vec![ID_B]);
        assert_eq!(open.active_card_id, None);
    }

    #[test]
    fn closing_a_project_removes_only_its_cards() {
        let mut open = saved(
            vec![card(ID, "acme", None), card(ID_B, "resql", None)],
            ID_B,
        );

        assert!(remove_project_cards(&mut open, "acme"));

        assert_eq!(ids(&open), vec![ID_B]);
        assert_eq!(open.active_card_id.as_deref(), Some(ID_B));
    }

    #[test]
    fn chunks_update_the_session_id_and_the_turn_flag_of_their_card() {
        let mut open = saved(vec![card(ID, "acme", None)], ID);
        let started = StreamChunk::TurnStarted {
            origin: crate::chat::TurnOrigin::User,
        };
        let init = StreamChunk::SystemInit {
            model: String::new(),
            session_id: Some(SESSION.to_string()),
            slash_commands: None,
        };

        assert!(CardUpdate::from_chunk(&started)
            .unwrap()
            .apply(&mut open, ID));
        assert!(CardUpdate::from_chunk(&init).unwrap().apply(&mut open, ID));
        assert!(!CardUpdate::from_chunk(&init).unwrap().apply(&mut open, ID));

        assert_eq!(
            open.cards,
            vec![OpenCard {
                turn_in_progress: true,
                ..card(ID, "acme", Some(SESSION))
            }]
        );
    }

    #[test]
    fn a_chunk_for_a_tab_without_a_card_or_without_effect_changes_nothing() {
        let mut open = saved(vec![card(ID, "acme", None)], ID);
        let started = StreamChunk::TurnStarted {
            origin: crate::chat::TurnOrigin::User,
        };
        let text = StreamChunk::Text {
            content: "hi".to_string(),
        };
        let bad_session = StreamChunk::SystemInit {
            model: String::new(),
            session_id: Some("not-a-uuid".to_string()),
            slash_commands: None,
        };

        assert!(!CardUpdate::from_chunk(&started)
            .unwrap()
            .apply(&mut open, ID_B));
        assert!(CardUpdate::from_chunk(&text).is_none());
        assert!(CardUpdate::from_chunk(&bad_session).is_none());
    }

    #[test]
    fn a_card_without_a_started_session_loads_with_its_saved_session_and_turn_flag() {
        let dir = tempfile::tempdir().unwrap();
        let held = OpenCard {
            turn_in_progress: true,
            ..card(ID, "acme", Some(SESSION))
        };
        let on_disk = saved(vec![held.clone(), card(ID_B, "gone", None)], ID);
        crate::session::write_open_cards(dir.path(), &on_disk).unwrap();

        let open = load_cards_among(dir.path(), || Ok(vec!["acme".to_string()]));

        assert_eq!(open, saved(vec![held], ID));
    }

    #[test]
    fn an_unreadable_project_list_keeps_the_valid_saved_cards() {
        let dir = tempfile::tempdir().unwrap();
        let on_disk = saved(vec![card(ID, "acme", None), card("bad", "acme", None)], ID);
        crate::session::write_open_cards(dir.path(), &on_disk).unwrap();

        let open = load_cards_among(dir.path(), || Err(anyhow::anyhow!("unreadable")));

        assert_eq!(open, saved(vec![card(ID, "acme", None)], ID));
    }

    #[test]
    fn a_resumed_session_takes_the_conversation_id_and_clears_the_turn_flag() {
        let held = OpenCard {
            turn_in_progress: true,
            ..card(ID, "acme", Some(SESSION))
        };
        let mut open = saved(vec![held], ID);

        assert!(CardUpdate::session_started(Some(SESSION_B)).apply(&mut open, ID));
        assert!(!CardUpdate::session_started(Some(SESSION_B)).apply(&mut open, ID));

        assert_eq!(open.cards, vec![card(ID, "acme", Some(SESSION_B))]);
    }

    #[test]
    fn a_fresh_session_clears_the_conversation_id() {
        let mut open = saved(vec![card(ID, "acme", Some(SESSION))], ID);

        assert!(CardUpdate::session_started(None).apply(&mut open, ID));

        assert_eq!(open.cards, vec![card(ID, "acme", None)]);
    }
}

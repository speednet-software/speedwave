use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use speedwave_runtime::api::harness_session::InstanceSlot;
use speedwave_runtime::api::resources::MAX_CHAT_TABS;

use crate::chat::{ChatSession, RanOn};
use speedwave_runtime::api::llm_selection::ConversationPair;

pub(crate) const MSG_TRANSCRIPT_OPEN_IN_OTHER_TAB: &str =
    "conversation is already open in another tab";

pub(crate) const MSG_TAB_LIMIT_REACHED: &str = "tab limit reached";

pub(crate) fn validate_tab_id(tab_id: &str) -> Result<(), String> {
    speedwave_runtime::api::harness_session::validate_session_id(tab_id)
}

#[derive(Clone)]
pub(crate) struct TabEntry {
    pub(crate) session: Arc<Mutex<ChatSession>>,
    pub(crate) start_serialize: Arc<Mutex<()>>,
    pub(crate) project: String,
    pub(crate) transcript: Arc<Mutex<Option<String>>>,
    instance: InstanceSlot,
    seq: u64,
}

#[derive(Default)]
pub struct ChatSessions {
    tabs: Mutex<HashMap<String, TabEntry>>,
    next_seq: AtomicU64,
}

pub type SharedChatSessions = Arc<ChatSessions>;

impl TabEntry {
    pub(crate) fn fresh_session(&self, tab_id: &str, ran_on: Option<RanOn>) -> ChatSession {
        ChatSession::new(&self.project, tab_id, self.transcript.clone())
            .sharing_instance(self.instance.clone())
            .after(ran_on)
    }

    pub(crate) fn ran_on(&self) -> Option<RanOn> {
        self.session
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .ran_on()
    }

    pub(crate) fn pair_of(&self, transcript: &str) -> Option<ConversationPair> {
        self.ran_on()
            .filter(|ran| ran.transcript.as_deref() == Some(transcript))
            .map(|ran| ran.pair)
    }
}

impl ChatSessions {
    pub(crate) fn prepare(&self, tab_id: &str, project: &str) -> Result<TabEntry, String> {
        let (entry, replaced) = {
            let mut tabs = self.lock_tabs();
            if !tabs.contains_key(tab_id) && tabs.len() >= MAX_CHAT_TABS as usize {
                return Err(MSG_TAB_LIMIT_REACHED.to_string());
            }
            let seq = self.next_seq.fetch_add(1, Ordering::Relaxed);
            match tabs.get_mut(tab_id) {
                Some(entry) if entry.project == project => {
                    entry.seq = seq;
                    (entry.clone(), None)
                }
                _ => {
                    let transcript = Arc::new(Mutex::new(None));
                    let session = ChatSession::new(project, tab_id, transcript.clone());
                    let entry = TabEntry {
                        instance: session.instance_handle(),
                        session: Arc::new(Mutex::new(session)),
                        start_serialize: Arc::new(Mutex::new(())),
                        project: project.to_string(),
                        transcript,
                        seq,
                    };
                    let replaced = tabs.insert(tab_id.to_string(), entry.clone());
                    (entry, replaced)
                }
            }
        };
        if let Some(old) = replaced {
            match old.session.lock() {
                Ok(mut session) => {
                    if let Err(e) = session.stop() {
                        log::warn!("failed to stop the replaced chat session for this tab: {e}");
                    }
                }
                Err(poisoned) => {
                    if let Err(e) = poisoned.into_inner().stop() {
                        log::warn!(
                            "failed to stop a poisoned replaced chat session for this tab: {e}"
                        );
                    }
                }
            }
        }
        Ok(entry)
    }

    pub(crate) fn remove(&self, tab_id: &str) -> Option<Arc<Mutex<ChatSession>>> {
        self.lock_tabs().remove(tab_id).map(|e| e.session)
    }

    pub(crate) fn drain_all(&self) -> Vec<TabEntry> {
        self.lock_tabs().drain().map(|(_, e)| e).collect()
    }

    fn drain_project(&self, project: &str) -> Vec<TabEntry> {
        let mut tabs = self.lock_tabs();
        let ids: Vec<String> = tabs
            .iter()
            .filter(|(_, e)| e.project == project)
            .map(|(id, _)| id.clone())
            .collect();
        ids.iter().filter_map(|id| tabs.remove(id)).collect()
    }

    pub(crate) fn instance_ids_of_project(
        &self,
        project: &str,
    ) -> std::collections::BTreeSet<String> {
        self.lock_tabs()
            .values()
            .filter(|entry| entry.project == project)
            .filter_map(|entry| entry.instance.current())
            .collect()
    }

    fn lock_tabs(&self) -> std::sync::MutexGuard<'_, HashMap<String, TabEntry>> {
        self.tabs.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn entry(&self, tab_id: &str) -> Option<TabEntry> {
        self.lock_tabs().get(tab_id).cloned()
    }

    pub(crate) fn session_for_queries(
        &self,
        project: &str,
        tab_id: Option<&str>,
    ) -> Option<Arc<Mutex<ChatSession>>> {
        match tab_id {
            Some(tab_id) => self
                .entry(tab_id)
                .filter(|entry| entry.project == project)
                .map(|entry| entry.session),
            None => self.latest_that_answers(project),
        }
    }

    fn latest_that_answers(&self, project: &str) -> Option<Arc<Mutex<ChatSession>>> {
        let mut entries: Vec<TabEntry> = self
            .lock_tabs()
            .values()
            .filter(|entry| entry.project == project)
            .cloned()
            .collect();
        entries.sort_by_key(|entry| std::cmp::Reverse(entry.seq));
        let answering = entries.iter().position(|entry| {
            entry.session.try_lock().is_ok_and(|session| {
                session
                    .provider_kind()
                    .is_some_and(|kind| kind.is_anthropic())
            })
        });
        let chosen = answering.unwrap_or_default();
        entries.into_iter().nth(chosen).map(|entry| entry.session)
    }

    pub(crate) fn check_transcript_free(
        &self,
        tab_id: &str,
        transcript: Option<&str>,
    ) -> Result<(), String> {
        let tabs = self.lock_tabs();
        Self::ensure_transcript_free(&tabs, tab_id, transcript)
    }

    pub(crate) fn claim_transcript(
        &self,
        tab_id: &str,
        transcript: Option<&str>,
    ) -> Result<(), String> {
        let tabs = self.lock_tabs();
        Self::ensure_transcript_free(&tabs, tab_id, transcript)?;
        if let Some(entry) = tabs.get(tab_id) {
            *entry
                .transcript
                .lock()
                .unwrap_or_else(PoisonError::into_inner) = transcript.map(str::to_string);
        }
        Ok(())
    }

    pub(crate) fn tab_owning_transcript(&self, transcript: &str) -> Option<String> {
        self.lock_tabs()
            .iter()
            .find(|(_, e)| Self::holds_transcript(e, transcript))
            .map(|(id, _)| id.clone())
    }

    fn ensure_transcript_free(
        tabs: &HashMap<String, TabEntry>,
        tab_id: &str,
        transcript: Option<&str>,
    ) -> Result<(), String> {
        let Some(sid) = transcript else {
            return Ok(());
        };
        let taken_elsewhere = tabs
            .iter()
            .any(|(id, e)| id != tab_id && Self::holds_transcript(e, sid));
        if taken_elsewhere {
            return Err(MSG_TRANSCRIPT_OPEN_IN_OTHER_TAB.to_string());
        }
        Ok(())
    }

    fn holds_transcript(entry: &TabEntry, transcript: &str) -> bool {
        entry
            .transcript
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_deref()
            == Some(transcript)
    }

    pub(crate) fn other_entry_for_project(&self, project: &str, tab_id: &str) -> bool {
        self.lock_tabs()
            .iter()
            .any(|(id, e)| id != tab_id && e.project == project)
    }
}

pub(crate) fn clear_chat_sessions(registry: &SharedChatSessions) {
    stop_sessions(registry.drain_all());
}

pub(crate) fn close_project_chat_sessions(registry: &SharedChatSessions, project: &str) {
    stop_sessions(registry.drain_project(project));
}

fn stop_sessions(entries: Vec<TabEntry>) {
    for entry in entries {
        let _serialize = entry
            .start_serialize
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        match entry.session.lock() {
            Ok(mut session) => {
                if let Err(e) = session.stop() {
                    log::warn!("failed to stop a chat session while closing tabs: {e}");
                }
            }
            Err(poisoned) => {
                if let Err(e) = poisoned.into_inner().stop() {
                    log::warn!("failed to stop a poisoned chat session while closing tabs: {e}");
                }
            }
        }
    }
}

#[cfg(test)]
pub(crate) mod test_support {
    use super::{Arc, ChatSessions, SharedChatSessions, TabEntry};

    pub(crate) const TEST_TAB_ID: &str = "550e8400-e29b-41d4-a716-446655440000";

    #[expect(
        clippy::expect_used,
        reason = "test support: a full registry here is a broken fixture"
    )]
    pub(crate) fn registry_with(project: &str) -> (SharedChatSessions, TabEntry) {
        let reg: SharedChatSessions = Arc::new(ChatSessions::default());
        let entry = reg
            .prepare(TEST_TAB_ID, project)
            .expect("an empty registry must accept the first tab");
        (reg, entry)
    }
}

#[cfg(test)]
#[expect(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test assertions may unwrap/expect freely"
)]
mod tests {
    use super::*;

    const TAB_A: &str = "550e8400-e29b-41d4-a716-446655440000";
    const TAB_B: &str = "550e8400-e29b-41d4-a716-446655440001";
    const TAB_C: &str = "550e8400-e29b-41d4-a716-446655440002";
    const TAB_D: &str = "550e8400-e29b-41d4-a716-4466554400ff";
    const SID: &str = "6ba7b810-9dad-11d1-80b4-00c04fd430c8";

    fn registry_at_cap() -> ChatSessions {
        let reg = ChatSessions::default();
        for i in 0..u64::from(MAX_CHAT_TABS) {
            let tab = format!("550e8400-e29b-41d4-a716-{:012x}", 0x4466_5544_0000 + i);
            reg.prepare(&tab, "acme").unwrap();
        }
        assert!(
            [TAB_A, TAB_B, TAB_C].iter().all(|t| reg.entry(t).is_some()),
            "registry_at_cap plants the named tabs"
        );
        assert!(reg.entry(TAB_D).is_none(), "TAB_D stays outside the cap");
        assert_eq!(
            reg.lock_tabs().len(),
            MAX_CHAT_TABS as usize,
            "registry_at_cap plants exactly the cap"
        );
        reg
    }

    fn start_instance(reg: &ChatSessions, tab: &str, id: &str) {
        reg.lock_tabs().get_mut(tab).unwrap().instance = InstanceSlot::holding_for_test(id);
    }

    #[test]
    fn the_instance_ids_of_a_project_are_those_its_tabs_started() {
        let reg = ChatSessions::default();
        reg.prepare(TAB_A, "acme").unwrap();
        reg.prepare(TAB_B, "acme").unwrap();
        reg.prepare(TAB_C, "acme").unwrap();
        reg.prepare(TAB_D, "globex").unwrap();
        start_instance(&reg, TAB_A, "inst-a");
        start_instance(&reg, TAB_B, "inst-b");
        start_instance(&reg, TAB_D, "inst-g");

        let ids = reg.instance_ids_of_project("acme");

        assert_eq!(
            ids.into_iter().collect::<Vec<_>>(),
            vec!["inst-a".to_string(), "inst-b".to_string()]
        );
        assert!(reg.instance_ids_of_project("nobody").is_empty());
    }

    #[test]
    fn a_fresh_session_carries_the_transcript_and_instance_of_its_entry() {
        let reg = ChatSessions::default();
        reg.prepare(TAB_A, "acme").unwrap();
        start_instance(&reg, TAB_A, "inst-a");
        let entry = reg.entry(TAB_A).unwrap();

        let fresh = entry.fresh_session(TAB_B, None);

        assert!(Arc::ptr_eq(&fresh.transcript, &entry.transcript));
        assert_eq!(fresh.instance_handle().current().as_deref(), Some("inst-a"));
    }

    #[test]
    fn a_tab_keeps_reporting_its_instance_after_its_session_was_replaced() {
        let reg = ChatSessions::default();
        reg.prepare(TAB_A, "acme").unwrap();
        start_instance(&reg, TAB_A, "inst-a");
        let entry = reg.entry(TAB_A).unwrap();

        let fresh = entry.fresh_session(TAB_A, None);
        let stale = std::mem::replace(&mut *entry.session.lock().unwrap(), fresh);
        drop(stale);

        assert_eq!(
            reg.instance_ids_of_project("acme")
                .into_iter()
                .collect::<Vec<_>>(),
            vec!["inst-a".to_string()]
        );
    }

    #[test]
    fn a_new_tab_past_the_cap_is_rejected() {
        let reg = registry_at_cap();
        let Err(err) = reg.prepare(TAB_D, "acme") else {
            panic!("a new tab past the cap must be rejected");
        };
        assert_eq!(err, MSG_TAB_LIMIT_REACHED);
        assert!(reg.entry(TAB_D).is_none(), "the rejected tab must not land");
    }

    #[test]
    fn existing_tab_ids_keep_working_at_the_cap() {
        let reg = registry_at_cap();
        let before = reg.entry(TAB_A).unwrap();
        let same = reg.prepare(TAB_A, "acme").unwrap();
        assert!(Arc::ptr_eq(&before.session, &same.session));
        let switched = reg.prepare(TAB_B, "globex").unwrap();
        assert_eq!(switched.project, "globex");
        assert!(reg.prepare(TAB_D, "acme").is_err(), "cap still enforced");
    }

    #[test]
    fn close_then_open_succeeds_after_the_cap() {
        let reg = registry_at_cap();
        assert!(reg.prepare(TAB_D, "acme").is_err());
        reg.remove(TAB_C).unwrap();
        let entry = reg.prepare(TAB_D, "acme").unwrap();
        assert_eq!(entry.project, "acme");
        assert!(reg.prepare(TAB_C, "acme").is_err(), "the cap is re-reached");
    }

    #[test]
    fn valid_uuid_tab_id_is_accepted_and_junk_is_rejected() {
        assert!(validate_tab_id(TAB_A).is_ok());
        assert!(validate_tab_id("").is_err());
        assert!(validate_tab_id("../../etc/passwd").is_err());
        assert!(validate_tab_id("550E8400-E29B-41D4-A716-446655440000").is_err());
    }

    #[test]
    fn prepare_is_idempotent_per_tab_and_isolated_across_tabs() {
        let reg = ChatSessions::default();
        let a1 = reg.prepare(TAB_A, "acme").unwrap();
        let a2 = reg.prepare(TAB_A, "acme").unwrap();
        assert!(Arc::ptr_eq(&a1.session, &a2.session));
        assert!(Arc::ptr_eq(&a1.start_serialize, &a2.start_serialize));
        let b = reg.prepare(TAB_B, "acme").unwrap();
        assert!(!Arc::ptr_eq(&a1.session, &b.session));
    }

    #[test]
    fn prepare_with_a_different_project_replaces_the_entry() {
        let reg = ChatSessions::default();
        let old = reg.prepare(TAB_A, "acme").unwrap();
        let new = reg.prepare(TAB_A, "globex").unwrap();
        assert!(!Arc::ptr_eq(&old.session, &new.session));
        assert_eq!(new.project, "globex");
    }

    fn asked(
        reg: &ChatSessions,
        project: &str,
        tab: Option<&str>,
    ) -> Option<Arc<Mutex<ChatSession>>> {
        reg.session_for_queries(project, tab)
    }

    #[test]
    fn a_question_about_a_project_goes_to_its_most_recently_prepared_tab() {
        let reg = ChatSessions::default();
        reg.prepare(TAB_A, "acme").unwrap();
        let b = reg.prepare(TAB_B, "acme").unwrap();
        assert!(Arc::ptr_eq(&asked(&reg, "acme", None).unwrap(), &b.session));

        let a = reg.prepare(TAB_A, "acme").unwrap();

        assert!(Arc::ptr_eq(&asked(&reg, "acme", None).unwrap(), &a.session));
        assert!(asked(&reg, "other", None).is_none());
    }

    #[test]
    fn a_question_about_a_tab_goes_to_that_tab_of_the_project_only() {
        let reg = ChatSessions::default();
        let a = reg.prepare(TAB_A, "acme").unwrap();
        reg.prepare(TAB_B, "acme").unwrap();

        assert!(Arc::ptr_eq(
            &asked(&reg, "acme", Some(TAB_A)).unwrap(),
            &a.session
        ));
        assert!(asked(&reg, "globex", Some(TAB_A)).is_none());
        assert!(asked(&reg, "acme", Some(TAB_C)).is_none());
    }

    fn ran_on(transcript: &str) -> RanOn {
        RanOn {
            transcript: Some(transcript.to_string()),
            pair: ConversationPair {
                pair: speedwave_runtime::api::llm_selection::DefaultPair {
                    harness: "claude-code".to_string(),
                    model: Some("vendor/x".to_string()),
                    configuration_id: "openrouter".to_string(),
                },
                context_tokens: None,
            },
        }
    }

    #[test]
    fn a_tab_whose_session_was_replaced_keeps_the_pair_of_the_conversation_it_ran() {
        let reg = ChatSessions::default();
        let entry = reg.prepare(TAB_A, "acme").unwrap();
        let ran = ran_on(SID);
        assert_eq!(entry.ran_on(), None);

        *entry.session.lock().unwrap() = entry.fresh_session(TAB_A, Some(ran.clone()));
        reg.claim_transcript(TAB_A, None).unwrap();

        assert_eq!(entry.ran_on(), Some(ran.clone()));
        assert_eq!(entry.pair_of(SID), Some(ran.pair));
        assert_eq!(entry.pair_of(TAB_B), None);
    }

    #[test]
    fn claim_transcript_blocks_a_second_tab_and_frees_on_remove() {
        let reg = ChatSessions::default();
        reg.prepare(TAB_A, "acme").unwrap();
        reg.prepare(TAB_B, "acme").unwrap();
        reg.claim_transcript(TAB_A, Some(SID)).unwrap();
        let err = reg.claim_transcript(TAB_B, Some(SID)).unwrap_err();
        assert_eq!(err, MSG_TRANSCRIPT_OPEN_IN_OTHER_TAB);
        reg.claim_transcript(TAB_A, Some(SID)).unwrap();
        reg.remove(TAB_A).unwrap();
        reg.claim_transcript(TAB_B, Some(SID)).unwrap();
    }

    #[test]
    fn check_transcript_free_rejects_a_transcript_held_elsewhere_and_writes_nothing() {
        let reg = ChatSessions::default();
        let a = reg.prepare(TAB_A, "acme").unwrap();
        let b = reg.prepare(TAB_B, "acme").unwrap();
        reg.claim_transcript(TAB_A, Some(SID)).unwrap();

        let err = reg.check_transcript_free(TAB_B, Some(SID)).unwrap_err();

        assert_eq!(err, MSG_TRANSCRIPT_OPEN_IN_OTHER_TAB);
        assert_eq!(a.transcript.lock().unwrap().as_deref(), Some(SID));
        assert_eq!(b.transcript.lock().unwrap().as_deref(), None);
        reg.check_transcript_free(TAB_A, Some(SID)).unwrap();
        reg.check_transcript_free(TAB_B, None).unwrap();
        assert_eq!(b.transcript.lock().unwrap().as_deref(), None);
    }

    #[test]
    fn tab_owning_transcript_names_the_holder_until_it_is_removed() {
        let reg = ChatSessions::default();
        reg.prepare(TAB_A, "acme").unwrap();
        reg.prepare(TAB_B, "acme").unwrap();
        assert_eq!(reg.tab_owning_transcript(SID), None);

        reg.claim_transcript(TAB_B, Some(SID)).unwrap();
        assert_eq!(reg.tab_owning_transcript(SID).as_deref(), Some(TAB_B));

        reg.remove(TAB_B).unwrap();
        assert_eq!(reg.tab_owning_transcript(SID), None);
    }

    #[test]
    fn claim_transcript_with_none_clears_the_slot() {
        let reg = ChatSessions::default();
        reg.prepare(TAB_A, "acme").unwrap();
        reg.prepare(TAB_B, "acme").unwrap();
        reg.claim_transcript(TAB_A, Some(SID)).unwrap();
        reg.claim_transcript(TAB_A, None).unwrap();
        reg.claim_transcript(TAB_B, Some(SID)).unwrap();
    }

    #[test]
    fn drain_all_empties_the_registry() {
        let reg = ChatSessions::default();
        reg.prepare(TAB_A, "acme").unwrap();
        reg.prepare(TAB_B, "globex").unwrap();
        assert_eq!(reg.drain_all().len(), 2);
        assert!(reg.entry(TAB_A).is_none());
        assert!(reg.entry(TAB_B).is_none());
    }

    #[test]
    fn drain_project_removes_only_the_tabs_of_that_project() {
        let reg = ChatSessions::default();
        reg.prepare(TAB_A, "acme").unwrap();
        reg.prepare(TAB_B, "globex").unwrap();
        reg.prepare(TAB_C, "acme").unwrap();
        let drained = reg.drain_project("acme");
        assert_eq!(drained.len(), 2);
        assert!(drained.iter().all(|e| e.project == "acme"));
        assert!(reg.entry(TAB_A).is_none());
        assert!(reg.entry(TAB_C).is_none());
        assert!(reg.entry(TAB_B).is_some());
    }

    #[test]
    fn drain_project_of_a_project_without_tabs_changes_nothing() {
        let reg = ChatSessions::default();
        reg.prepare(TAB_A, "acme").unwrap();
        assert!(reg.drain_project("globex").is_empty());
        assert!(reg.entry(TAB_A).is_some());
    }

    #[test]
    fn other_entry_for_project_sees_only_sibling_tabs_of_the_same_project() {
        let reg = ChatSessions::default();
        reg.prepare(TAB_A, "acme").unwrap();
        assert!(!reg.other_entry_for_project("acme", TAB_A));
        reg.prepare(TAB_B, "globex").unwrap();
        assert!(!reg.other_entry_for_project("acme", TAB_A));
        reg.prepare(TAB_B, "acme").unwrap();
        assert!(reg.other_entry_for_project("acme", TAB_A));
    }

    #[test]
    fn prepare_assigns_the_seq_under_the_map_lock() {
        let source = include_str!("chat_registry.rs");
        let after_sig = source
            .split("fn prepare(")
            .nth(1)
            .expect("prepare must exist");
        let body = &after_sig[..after_sig.find("\n    }").expect("prepare must close")];
        let lock_pos = body.find("lock_tabs").expect("prepare must lock the map");
        let seq_pos = body.find("fetch_add").expect("prepare must bump the seq");
        assert!(
            lock_pos < seq_pos,
            "the seq must be assigned under the map lock so seq order matches insertion order"
        );
    }

    #[test]
    fn prepare_with_a_different_project_replaces_and_stops_the_old_entry() {
        let reg = ChatSessions::default();
        let old = reg.prepare(TAB_A, "acme").unwrap();
        let new = reg.prepare(TAB_A, "globex").unwrap();
        assert!(!Arc::ptr_eq(&old.session, &new.session));
        assert_eq!(new.project, "globex");

        let source = include_str!("chat_registry.rs");
        let after_sig = source
            .split("fn prepare(")
            .nth(1)
            .expect("prepare must exist");
        let body = &after_sig[..after_sig.find("\n    }").expect("prepare must close")];
        let insert_pos = body
            .find("tabs.insert(tab_id.to_string(), entry.clone())")
            .expect("prepare must insert the new entry into the map");
        let lock_scope_end = body[insert_pos..]
            .find("\n        };")
            .map(|p| p + insert_pos)
            .expect("prepare must close the map-lock scope after the insert");
        let stop_pos = body
            .find(".stop()")
            .expect("prepare must stop the replaced session");
        assert!(
            lock_scope_end < stop_pos,
            "the replaced session must be stopped only after the map lock's scope has ended"
        );
        let warn_pos = body
            .find("log::warn!")
            .expect("prepare must log a warning when the replaced session fails to stop");
        assert!(
            stop_pos < warn_pos,
            "the warning must follow the stop call it reports on"
        );
    }

    #[test]
    fn test_support_registry_with_prepares_one_tab_for_the_project() {
        let (reg, entry) = test_support::registry_with("acme");
        assert_eq!(entry.project, "acme");
        assert!(Arc::ptr_eq(
            &reg.entry(test_support::TEST_TAB_ID).unwrap().session,
            &entry.session
        ));
    }

    #[test]
    fn clear_chat_sessions_empties_the_registry_and_leaves_it_usable() {
        let reg: SharedChatSessions = Arc::new(ChatSessions::default());
        reg.prepare(TAB_A, "acme").unwrap();
        reg.prepare(TAB_B, "globex").unwrap();
        reg.prepare(TAB_C, "acme").unwrap();
        clear_chat_sessions(&reg);
        assert!(reg.entry(TAB_A).is_none());
        assert!(reg.entry(TAB_B).is_none());
        assert!(reg.entry(TAB_C).is_none());
        let entry = reg.prepare(TAB_A, "acme").unwrap();
        assert_eq!(entry.project, "acme");
        assert!(reg.entry(TAB_A).is_some());
    }

    #[test]
    fn clear_chat_sessions_on_an_empty_registry_is_a_noop() {
        let reg: SharedChatSessions = Arc::new(ChatSessions::default());
        clear_chat_sessions(&reg);
        assert!(reg.entry(TAB_A).is_none());
    }

    #[test]
    fn clear_chat_sessions_survives_a_poisoned_session() {
        let reg: SharedChatSessions = Arc::new(ChatSessions::default());
        let entry = reg.prepare(TAB_A, "acme").unwrap();
        let arc_clone = entry.session.clone();
        let _ = std::thread::spawn(move || {
            let _guard = arc_clone.lock().unwrap();
            panic!("poison the mutex");
        })
        .join();
        clear_chat_sessions(&reg);
        assert!(reg.entry(TAB_A).is_none());
    }

    #[test]
    fn closing_tabs_waits_out_a_tab_start_that_is_in_progress() {
        let reg: SharedChatSessions = Arc::new(ChatSessions::default());
        let entry = reg.prepare(TAB_A, "acme").unwrap();
        let start_in_progress = entry.start_serialize.lock().unwrap();
        let closed = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let closing = std::thread::spawn({
            let reg = reg.clone();
            let closed = closed.clone();
            move || {
                close_project_chat_sessions(&reg, "acme");
                closed.store(true, std::sync::atomic::Ordering::SeqCst);
            }
        });
        std::thread::sleep(std::time::Duration::from_millis(150));
        assert!(!closed.load(std::sync::atomic::Ordering::SeqCst));
        drop(start_in_progress);
        closing.join().expect("the closing thread finishes");
        assert!(closed.load(std::sync::atomic::Ordering::SeqCst));
    }
}

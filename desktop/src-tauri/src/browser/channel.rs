use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::Value;
use speedwave_browser_journal::{Event, Outcome, RevokedBy};
use speedwave_browser_policy::{
    decide, error_result, failure, list_tabs_output, read_page_output, screenshot_result,
    success_result, Decision, Denial, ScreenshotAccess, Session, Tool,
};
use speedwave_browser_protocol::{
    instance_id, Body, EcdhKeyPair, ErrorCode, EventBody, EventKind, InstanceId, Op, OpCallBody,
    OpOutput, OpResultBody, Origin, PairRevokeBody, PairingId, SessionCloseBody,
    SessionCloseReason, SessionId, TabRef, INSTANCE_PURPOSE,
};
use tokio::sync::{mpsc, oneshot, OwnedSemaphorePermit, Semaphore};
use zeroize::Zeroizing;

use super::journal::Journal;
use super::pairing::{ConfirmError, PairingRecord, PairingStore, PairingWindows, StartError};

const MAX_CONNECTIONS: usize = 8;
pub(super) const OP_TIMEOUT: Duration = Duration::from_secs(30);

pub(super) type InstallSecret =
    Arc<dyn Fn(&str, &[u8]) -> Result<Zeroizing<[u8; 32]>, String> + Send + Sync>;

pub(super) enum LinkCommand {
    Send {
        body: Body,
        session: Option<SessionId>,
    },
    OpCall {
        body: OpCallBody,
        session: SessionId,
        reply: oneshot::Sender<OpResultBody>,
    },
    Close,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Caller {
    pub(super) project: String,
    pub(super) screenshot: ScreenshotAccess,
}

struct Link {
    conn: u64,
    tx: mpsc::UnboundedSender<LinkCommand>,
}

struct OpenSession {
    session: Session,
    pairing: PairingId,
}

#[derive(Default)]
struct State {
    project: Option<String>,
    links: HashMap<PairingId, Link>,
    session: Option<OpenSession>,
    pairing: PairingWindows,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub(crate) struct PairingWindowView {
    pub(crate) pending: bool,
    pub(crate) expires_in_s: u64,
    pub(crate) unpacked: bool,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub(crate) struct PairingView {
    pub(crate) pairing_id: String,
    pub(crate) label: String,
    pub(crate) browser: String,
    pub(crate) created: String,
    pub(crate) last_seen: String,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub(crate) struct SessionView {
    pub(crate) project: String,
    pub(crate) tabs: usize,
}

pub(super) struct ChannelStatus {
    pub(super) pairing: PairingWindowView,
    pub(super) connected: bool,
    pub(super) session: Option<SessionView>,
}

pub(super) struct Channel {
    secret: InstallSecret,
    journal: Journal,
    store: PairingStore,
    state: Mutex<State>,
    connections: Arc<Semaphore>,
    next_conn: AtomicU64,
}

impl Channel {
    pub(super) fn new(browser_dir: PathBuf, secret: InstallSecret) -> Arc<Self> {
        Arc::new(Self {
            secret,
            journal: Journal::new(browser_dir.clone()),
            store: PairingStore::new(browser_dir),
            state: Mutex::new(State::default()),
            connections: Arc::new(Semaphore::new(MAX_CONNECTIONS)),
            next_conn: AtomicU64::new(1),
        })
    }

    pub(super) fn journal(&self) -> &Journal {
        &self.journal
    }

    pub(super) fn store(&self) -> &PairingStore {
        &self.store
    }

    pub(super) fn try_connection(&self) -> Option<(OwnedSemaphorePermit, u64)> {
        let permit = Arc::clone(&self.connections).try_acquire_owned().ok()?;
        Some((permit, self.next_conn.fetch_add(1, Ordering::Relaxed)))
    }

    pub(super) fn pairing_key_pair(&self, id: &PairingId) -> Result<EcdhKeyPair, String> {
        EcdhKeyPair::desktop_pairing(id, |purpose, context| (self.secret)(purpose, context))
            .map_err(|e| e.to_string())
    }

    pub(super) fn instance(&self) -> Result<InstanceId, String> {
        (self.secret)(INSTANCE_PURPOSE, b"").map(|secret| instance_id(&secret))
    }

    pub(super) fn project(&self) -> Option<String> {
        self.lock().project.clone()
    }

    pub(super) fn set_project(&self, project: Option<String>, reason: SessionCloseReason) {
        let closed = {
            let mut state = self.lock();
            state.project = project;
            let stale = state
                .session
                .as_ref()
                .is_some_and(|open| state.project.as_deref() != Some(open.session.project()));
            if stale {
                close_session_locked(&mut state, reason)
            } else {
                None
            }
        };
        self.journal_closed(closed);
    }

    pub(super) fn shutdown(&self) {
        let closed = {
            let mut state = self.lock();
            let closed = close_session_locked(&mut state, SessionCloseReason::Shutdown);
            for (_, link) in state.links.drain() {
                let _ = link.tx.send(LinkCommand::Close);
            }
            closed
        };
        self.journal_closed(closed);
    }

    pub(super) fn start_pairing(&self) -> Result<Duration, String> {
        let now = Instant::now();
        match self.lock().pairing.start(now) {
            Ok(expires) => Ok(expires.saturating_duration_since(now)),
            Err(StartError::Busy) => Err("A pairing window is already open.".into()),
            Err(StartError::RateLimited) => {
                Err("Too many pairing attempts failed in the last hour. Try again later.".into())
            }
        }
    }

    pub(super) fn confirm_pairing(&self, code: &str) -> Result<(), String> {
        let confirmed = self
            .lock()
            .pairing
            .confirm(Instant::now(), code)
            .map_err(|e| match e {
                ConfirmError::NoWindow => "No pairing is in progress. Start pairing again.",
                ConfirmError::NotReady => {
                    "No browser is waiting for a code yet. Start pairing in the Speedwave panel in Chrome."
                }
                ConfirmError::WrongCode => "The code does not match. Start pairing again.",
            })?;
        let pairing_id = confirmed.record.pairing_id;
        let browser = confirmed.record.browser.clone();
        if let Err(e) = self.store.add(confirmed.record) {
            log::error!("saving the browser pairing failed: {e}");
            let _ = confirmed.decided.send(false);
            return Err("The pairing could not be saved. Start pairing again.".into());
        }
        if confirmed.decided.send(true).is_err() {
            if let Err(e) = self.store.remove(&pairing_id) {
                log::error!("removing the browser pairing nobody waited for failed: {e}");
            }
            return Err(
                "The browser stopped waiting for the code. Start pairing again in the Speedwave panel in Chrome."
                    .into(),
            );
        }
        self.journal.connection(Event::PairingCreated {
            pairing_id,
            browser,
        });
        log::info!("browser pairing created");
        Ok(())
    }

    pub(super) fn begin_exchange(&self) -> Option<u64> {
        self.lock().pairing.begin_exchange(Instant::now())
    }

    pub(super) fn offer_code(
        &self,
        exchange: u64,
        code: String,
        record: PairingRecord,
    ) -> Option<(oneshot::Receiver<bool>, Instant)> {
        self.lock()
            .pairing
            .offer(Instant::now(), exchange, code, record)
    }

    pub(super) fn abandon_exchange(&self, exchange: u64) {
        self.lock().pairing.abandon(Instant::now(), exchange);
    }

    pub(super) fn touch(&self, id: &PairingId) {
        if let Err(e) = self.store.touch(id, &super::now_rfc3339()) {
            log::warn!("updating the last use of a browser pairing failed: {e}");
        }
    }

    pub(super) fn revoke(&self, id: &PairingId, by: RevokedBy) -> Result<bool, String> {
        let (removed, closed) = {
            let mut state = self.lock();
            let removed = self.store.remove(id).map_err(|e| {
                log::error!("removing a browser pairing failed: {e}");
                "The pairing could not be removed.".to_string()
            })?;
            let owns_session = state.session.as_ref().is_some_and(|s| s.pairing == *id);
            let closed = if owns_session {
                close_session_locked(&mut state, SessionCloseReason::Closed)
            } else {
                None
            };
            if let Some(link) = state.links.remove(id) {
                if by == RevokedBy::Desktop {
                    let _ = link.tx.send(LinkCommand::Send {
                        body: Body::PairRevoke(PairRevokeBody { pairing_id: *id }),
                        session: None,
                    });
                }
                let _ = link.tx.send(LinkCommand::Close);
            }
            (removed, closed)
        };
        self.journal_closed(closed);
        if removed {
            self.journal.connection(Event::PairingRevoked {
                pairing_id: *id,
                by,
            });
            log::info!("browser pairing revoked");
        }
        Ok(removed)
    }

    pub(super) fn attach_link(
        &self,
        pairing: PairingId,
        conn: u64,
        tx: mpsc::UnboundedSender<LinkCommand>,
        lost_sessions: &[SessionId],
    ) {
        let closed = {
            let mut state = self.lock();
            if let Some(older) = state.links.insert(pairing, Link { conn, tx }) {
                let _ = older.tx.send(LinkCommand::Close);
            }
            let lost = state
                .session
                .as_ref()
                .is_some_and(|s| s.pairing == pairing && lost_sessions.contains(s.session.id()));
            if lost {
                close_session_locked(&mut state, SessionCloseReason::Closed)
            } else {
                None
            }
        };
        self.journal_closed(closed);
    }

    pub(super) fn detach_link(&self, pairing: &PairingId, conn: u64) {
        let mut state = self.lock();
        if state.links.get(pairing).is_some_and(|l| l.conn == conn) {
            state.links.remove(pairing);
        }
    }

    pub(super) fn request_session(&self, pairing: &PairingId) -> Result<SessionGrant, ErrorCode> {
        let (grant, replaced) = {
            let mut state = self.lock();
            if state
                .session
                .as_ref()
                .is_some_and(|s| s.pairing != *pairing)
            {
                return Err(ErrorCode::SessionBusy);
            }
            let project = state.project.clone().ok_or(ErrorCode::NoProject)?;
            let id = SessionId::new(format!("s{}", uuid::Uuid::new_v4().simple()))
                .map_err(|_| ErrorCode::Internal)?;
            let replaced = state.session.replace(OpenSession {
                session: Session::new(id.clone(), project.clone()),
                pairing: *pairing,
            });
            let replaced = replaced.map(|old| {
                (
                    old.session.project().to_string(),
                    old.session.id().clone(),
                    SessionCloseReason::Closed,
                )
            });
            let grant = SessionGrant {
                id,
                project,
                replaced: replaced.as_ref().map(|(_, id, _)| id.clone()),
            };
            (grant, replaced)
        };
        self.journal_closed(replaced);
        self.journal.project(
            &grant.project,
            Event::SessionOpened {
                session: grant.id.clone(),
            },
        );
        Ok(grant)
    }

    pub(super) fn event(&self, pairing: &PairingId, session: Option<&SessionId>, event: EventBody) {
        let record = {
            let mut state = self.lock();
            let Some(open) = state
                .session
                .as_mut()
                .filter(|o| o.pairing == *pairing && Some(o.session.id()) == session)
            else {
                log::debug!(
                    "browser event {} outside the open session",
                    event.kind.as_str()
                );
                return;
            };
            let project = open.session.project().to_string();
            let recorded = match (event.kind, event.tab, event.origin) {
                (EventKind::TabAdded, Some(tab), Some(origin)) => {
                    open.session.add_tab(
                        tab.clone(),
                        origin.clone(),
                        event.title.unwrap_or_default(),
                    );
                    Some(Event::TabAdded { tab, origin })
                }
                (EventKind::TabRemoved | EventKind::DebuggerDetached, Some(tab), _) => open
                    .session
                    .remove_tab(&tab)
                    .then_some(Event::TabRemoved { tab }),
                (EventKind::NavNavigated, Some(tab), Some(origin)) => {
                    open.session.navigate(&tab, origin);
                    None
                }
                _ => None,
            };
            recorded.map(|event| (project, event))
        };
        if let Some((project, event)) = record {
            self.journal.project(&project, event);
        }
    }

    pub(super) async fn call(&self, caller: &Caller, tool: &str, args: &Value) -> Value {
        let project = caller.project.as_str();
        let (outcome, tab, origin, result) = match self.call_inner(caller, tool, args).await {
            Ok(done) => (Outcome::Ok, done.tab, done.origin, done.result),
            Err((denial, tab, origin)) => (
                Outcome::Error(denial.code),
                tab,
                origin,
                error_result(&denial),
            ),
        };
        self.journal.project(
            project,
            Event::ToolCall {
                tool: Tool::from_name(tool).map(Tool::op),
                tab,
                origin,
                outcome,
            },
        );
        result
    }

    async fn call_inner(
        &self,
        caller: &Caller,
        tool: &str,
        args: &Value,
    ) -> Result<CallDone, CallFailed> {
        let project = caller.project.as_str();
        let (tx, session_id, op, tab, cursor, origin) = {
            let state = self.lock();
            let open = state
                .session
                .as_ref()
                .filter(|o| o.session.project() == project);
            let link = match open {
                Some(o) => state.links.get(&o.pairing),
                None => state.links.values().next(),
            };
            match decide(
                tool,
                args,
                link.is_some(),
                open.map(|o| &o.session),
                caller.screenshot,
            ) {
                Decision::Deny(denial) => return Err((denial, None, None)),
                Decision::Allow { op, tab, cursor } => {
                    let (Some(link), Some(open)) = (link, open) else {
                        return Err((failure(ErrorCode::NoSession), None, None));
                    };
                    let origin = tab
                        .as_ref()
                        .and_then(|t| open.session.tab(t))
                        .map(|t| t.origin.clone());
                    (
                        link.tx.clone(),
                        open.session.id().clone(),
                        op,
                        tab,
                        cursor,
                        origin,
                    )
                }
            }
        };
        let (reply, answer) = oneshot::channel();
        let sent = tx.send(LinkCommand::OpCall {
            body: OpCallBody {
                op,
                tab: tab.clone(),
                cursor,
            },
            session: session_id,
            reply,
        });
        let failed = |code| (failure(code), tab.clone(), origin.clone());
        if sent.is_err() {
            return Err(failed(ErrorCode::BrowserNotConnected));
        }
        let body = match tokio::time::timeout(OP_TIMEOUT, answer).await {
            Err(_) => return Err(failed(ErrorCode::Timeout)),
            Ok(Err(_)) => return Err(failed(ErrorCode::BrowserNotConnected)),
            Ok(Ok(body)) => body,
        };
        let result = match (body.error, body.result) {
            (Some(code), _) => return Err(failed(code)),
            (None, Some(OpOutput::ListTabs(list))) if op == Op::ListTabs => {
                let state = self.lock();
                let Some(open) = state
                    .session
                    .as_ref()
                    .filter(|o| o.session.project() == project)
                else {
                    return Err(failed(ErrorCode::NoSession));
                };
                success_result(list_tabs_output(&list.tabs, &open.session))
            }
            (None, Some(OpOutput::ReadPage(page)))
                if op == Op::ReadPage && Some(&page.tab) == tab.as_ref() =>
            {
                success_result(read_page_output(&page))
            }
            (None, Some(OpOutput::Screenshot(shot)))
                if op == Op::Screenshot && Some(&shot.tab) == tab.as_ref() =>
            {
                screenshot_result(&shot).map_err(failed)?
            }
            _ => return Err(failed(ErrorCode::Internal)),
        };
        Ok(CallDone {
            result,
            tab,
            origin,
        })
    }

    pub(super) fn status(&self) -> ChannelStatus {
        let mut state = self.lock();
        let remaining = state.pairing.remaining(Instant::now());
        ChannelStatus {
            pairing: PairingWindowView {
                pending: remaining.is_some(),
                expires_in_s: remaining.map_or(0, |r| r.as_secs()),
                unpacked: state
                    .pairing
                    .offered_origin()
                    .is_some_and(speedwave_browser_protocol::is_unpacked_origin),
            },
            connected: !state.links.is_empty(),
            session: state.session.as_ref().map(|o| SessionView {
                project: o.session.project().to_string(),
                tabs: o.session.tabs().count(),
            }),
        }
    }

    fn journal_closed(&self, closed: Option<(String, SessionId, SessionCloseReason)>) {
        if let Some((project, session, reason)) = closed {
            self.journal
                .project(&project, Event::SessionClosed { session, reason });
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

pub(super) struct SessionGrant {
    pub(super) id: SessionId,
    pub(super) project: String,
    pub(super) replaced: Option<SessionId>,
}

struct CallDone {
    result: Value,
    tab: Option<TabRef>,
    origin: Option<Origin>,
}

type CallFailed = (Denial, Option<TabRef>, Option<Origin>);

fn close_session_locked(
    state: &mut State,
    reason: SessionCloseReason,
) -> Option<(String, SessionId, SessionCloseReason)> {
    let open = state.session.take()?;
    let id = open.session.id().clone();
    if let Some(link) = state.links.get(&open.pairing) {
        let _ = link.tx.send(LinkCommand::Send {
            body: Body::SessionClose(SessionCloseBody { reason }),
            session: Some(id.clone()),
        });
    }
    Some((open.session.project().to_string(), id, reason))
}

pub(super) fn pairing_view(record: &PairingRecord) -> PairingView {
    PairingView {
        pairing_id: record.pairing_id.to_text(),
        label: record.label.clone(),
        browser: format!("{} {}", record.browser.brand.as_str(), record.browser.major),
        created: record.created.clone(),
        last_seen: record.last_seen.clone(),
    }
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "test assertions may unwrap freely")]
pub(super) mod tests {
    use super::*;
    use crate::browser::pairing::tests::record;
    use serde_json::json;
    use speedwave_browser_protocol::{
        JpegImage, ReadPageOutput, ScreenshotOutput, SkipReason, SkippedFrame,
    };

    pub(in crate::browser) fn channel(tmp: &std::path::Path) -> Arc<Channel> {
        let channel = Channel::new(tmp.join("browser"), crate::browser::install_secret(tmp));
        channel.set_project(Some("demo".into()), SessionCloseReason::ProjectChanged);
        channel
    }

    pub(in crate::browser) fn caller(project: &str, screenshot: ScreenshotAccess) -> Caller {
        Caller {
            project: project.into(),
            screenshot,
        }
    }

    fn demo() -> Caller {
        caller("demo", ScreenshotAccess::Disabled)
    }

    fn link(channel: &Channel, id: u8) -> mpsc::UnboundedReceiver<LinkCommand> {
        let (tx, rx) = mpsc::unbounded_channel();
        channel.attach_link(PairingId::new([id; 16]), u64::from(id), tx, &[]);
        rx
    }

    fn event(kind: EventKind, tab: &str, origin: Option<&str>) -> EventBody {
        EventBody {
            kind,
            tab: Some(TabRef::new(tab).unwrap()),
            origin: origin.map(|o| Origin::new(o).unwrap()),
            title: None,
        }
    }

    fn drain(rx: &mut mpsc::UnboundedReceiver<LinkCommand>) -> Vec<String> {
        let mut seen = Vec::new();
        while let Ok(command) = rx.try_recv() {
            seen.push(match command {
                LinkCommand::Send { body, .. } => body.frame_type().as_str().to_string(),
                LinkCommand::OpCall { .. } => "op.call".into(),
                LinkCommand::Close => "close".into(),
            });
        }
        seen
    }

    #[test]
    fn a_session_needs_a_project_and_there_is_only_one() {
        let tmp = tempfile::tempdir().unwrap();
        let channel = channel(tmp.path());
        let pairing = PairingId::new([1; 16]);
        channel.set_project(None, SessionCloseReason::IntegrationDisabled);
        assert_eq!(
            channel.request_session(&pairing).err(),
            Some(ErrorCode::NoProject)
        );
        channel.set_project(Some("demo".into()), SessionCloseReason::ProjectChanged);
        let grant = channel.request_session(&pairing).unwrap();
        assert_eq!(grant.project, "demo");
        assert_eq!(grant.replaced, None);
        assert_eq!(
            channel.request_session(&PairingId::new([2; 16])).err(),
            Some(ErrorCode::SessionBusy)
        );
    }

    #[test]
    fn the_pairing_of_the_open_session_replaces_it_on_a_new_request() {
        let tmp = tempfile::tempdir().unwrap();
        let channel = channel(tmp.path());
        let mut rx = link(&channel, 1);
        let pairing = PairingId::new([1; 16]);
        let first = channel.request_session(&pairing).unwrap();
        let second = channel.request_session(&pairing).unwrap();
        assert_ne!(second.id, first.id);
        assert_eq!(second.replaced, Some(first.id));
        assert!(drain(&mut rx).is_empty());
        assert_eq!(channel.status().session.unwrap().project, "demo");
        let journal = std::fs::read_dir(tmp.path().join("browser/audit/demo"))
            .unwrap()
            .map(|e| std::fs::read_to_string(e.unwrap().path()).unwrap())
            .collect::<String>();
        assert_eq!(journal.matches("\"kind\":\"session.closed\"").count(), 1);
    }

    #[test]
    fn events_add_move_and_remove_tabs_of_the_open_session_only() {
        let tmp = tempfile::tempdir().unwrap();
        let channel = channel(tmp.path());
        let pairing = PairingId::new([1; 16]);
        let session = channel.request_session(&pairing).unwrap().id;
        let tabs = || channel.status().session.unwrap().tabs;
        channel.event(
            &pairing,
            Some(&session),
            event(EventKind::TabAdded, "t1", Some("https://a.example")),
        );
        channel.event(
            &pairing,
            Some(&session),
            event(EventKind::TabAdded, "t2", Some("https://b.example")),
        );
        assert_eq!(tabs(), 2);
        channel.event(
            &PairingId::new([2; 16]),
            Some(&session),
            event(EventKind::TabRemoved, "t1", None),
        );
        channel.event(&pairing, None, event(EventKind::TabRemoved, "t1", None));
        assert_eq!(
            tabs(),
            2,
            "events of another pairing or without the session are ignored"
        );
        channel.event(
            &pairing,
            Some(&session),
            event(EventKind::NavNavigated, "t1", Some("https://c.example")),
        );
        channel.event(
            &pairing,
            Some(&session),
            event(EventKind::DebuggerDetached, "t1", None),
        );
        channel.event(
            &pairing,
            Some(&session),
            event(EventKind::TabRemoved, "t2", None),
        );
        assert_eq!(tabs(), 0);
        let journal = std::fs::read_dir(tmp.path().join("browser/audit/demo"))
            .unwrap()
            .map(|e| std::fs::read_to_string(e.unwrap().path()).unwrap())
            .collect::<String>();
        assert_eq!(journal.matches("\"kind\":\"tab.added\"").count(), 2);
        assert_eq!(journal.matches("\"kind\":\"tab.removed\"").count(), 2);
    }

    #[test]
    fn a_project_change_closes_the_session_on_its_link() {
        let tmp = tempfile::tempdir().unwrap();
        let channel = channel(tmp.path());
        let mut rx = link(&channel, 1);
        channel.request_session(&PairingId::new([1; 16])).unwrap();
        channel.set_project(Some("demo".into()), SessionCloseReason::ProjectChanged);
        assert!(channel.status().session.is_some());
        channel.set_project(Some("other".into()), SessionCloseReason::ProjectChanged);
        assert!(channel.status().session.is_none());
        assert_eq!(drain(&mut rx), ["session.close"]);
    }

    #[test]
    fn a_reconnect_that_lost_the_session_closes_it() {
        let tmp = tempfile::tempdir().unwrap();
        let channel = channel(tmp.path());
        let _first = link(&channel, 1);
        let session = channel
            .request_session(&PairingId::new([1; 16]))
            .unwrap()
            .id;
        let (tx, _second) = mpsc::unbounded_channel();
        channel.attach_link(PairingId::new([1; 16]), 9, tx, &[session]);
        assert!(channel.status().session.is_none());
        channel.detach_link(&PairingId::new([1; 16]), 1);
        assert!(
            channel.status().connected,
            "an old connection cannot detach the new link"
        );
        channel.detach_link(&PairingId::new([1; 16]), 9);
        assert!(!channel.status().connected);
    }

    #[test]
    fn a_desktop_revoke_tells_the_extension_and_closes_its_link() {
        let tmp = tempfile::tempdir().unwrap();
        let channel = channel(tmp.path());
        channel.store().add(record(1)).unwrap();
        let mut rx = link(&channel, 1);
        channel.request_session(&PairingId::new([1; 16])).unwrap();
        assert!(channel
            .revoke(&PairingId::new([1; 16]), RevokedBy::Desktop)
            .unwrap());
        assert_eq!(drain(&mut rx), ["session.close", "pair.revoke", "close"]);
        assert!(channel.store().list().is_empty());
        assert!(!channel
            .revoke(&PairingId::new([1; 16]), RevokedBy::Desktop)
            .unwrap());
        let journal = std::fs::read_dir(tmp.path().join("browser/journal"))
            .unwrap()
            .map(|e| std::fs::read_to_string(e.unwrap().path()).unwrap())
            .collect::<String>();
        assert_eq!(journal.matches("\"by\":\"desktop\"").count(), 1);
    }

    #[test]
    fn a_confirmed_code_nobody_waits_for_leaves_no_pairing() {
        let tmp = tempfile::tempdir().unwrap();
        let channel = channel(tmp.path());
        channel.start_pairing().unwrap();
        let exchange = channel.begin_exchange().unwrap();
        let (decided, _) = channel
            .offer_code(exchange, "123456".into(), record(1))
            .unwrap();
        drop(decided);
        let err = channel.confirm_pairing("123456").unwrap_err();
        assert!(err.contains("Start pairing again"), "{err}");
        assert!(channel.store().list().is_empty());
        let journal: String = std::fs::read_dir(tmp.path().join("browser/journal"))
            .into_iter()
            .flatten()
            .map(|e| std::fs::read_to_string(e.unwrap().path()).unwrap())
            .collect();
        assert!(!journal.contains("pairing.created"), "{journal}");
    }

    #[test]
    fn a_confirmed_code_creates_the_pairing_and_tells_the_browser() {
        let tmp = tempfile::tempdir().unwrap();
        let channel = channel(tmp.path());
        channel.start_pairing().unwrap();
        let exchange = channel.begin_exchange().unwrap();
        let (mut decided, _) = channel
            .offer_code(exchange, "123456".into(), record(1))
            .unwrap();
        channel.confirm_pairing("123456").unwrap();
        assert_eq!(decided.try_recv(), Ok(true));
        assert_eq!(channel.store().list(), vec![record(1)]);
    }

    #[test]
    fn the_status_marks_an_offer_from_the_unpacked_build() {
        let tmp = tempfile::tempdir().unwrap();
        let unpacked = channel(tmp.path());
        unpacked.start_pairing().unwrap();
        assert!(!unpacked.status().pairing.unpacked);
        let exchange = unpacked.begin_exchange().unwrap();
        let _offer = unpacked
            .offer_code(exchange, "123456".into(), record(1))
            .unwrap();
        assert!(unpacked.status().pairing.unpacked);

        let other = channel(&tmp.path().join("other"));
        other.start_pairing().unwrap();
        let exchange = other.begin_exchange().unwrap();
        let mut packed = record(2);
        packed.origin = "chrome-extension://aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa/".into();
        let _offer = other.offer_code(exchange, "123456".into(), packed).unwrap();
        assert!(!other.status().pairing.unpacked);
    }

    #[tokio::test]
    async fn an_argument_error_is_reported_before_a_missing_browser() {
        let tmp = tempfile::tempdir().unwrap();
        let channel = channel(tmp.path());
        let text = |result: Value| result["content"][0]["text"].as_str().unwrap().to_string();
        let unknown = text(channel.call(&demo(), "clickElement", &json!({})).await);
        assert!(
            unknown.contains("listTabs, readPage and screenshot"),
            "{unknown}"
        );
        let missing = text(channel.call(&demo(), "readPage", &json!({})).await);
        assert!(missing.starts_with("Error: Invalid tabRef."), "{missing}");
        let cursor = text(
            channel
                .call(&demo(), "readPage", &json!({"tabRef": "t1", "cursor": -1}))
                .await,
        );
        assert!(cursor.starts_with("Error: Invalid cursor"), "{cursor}");
        let off = text(
            channel
                .call(&demo(), "screenshot", &json!({"tabRef": "t1"}))
                .await,
        );
        assert!(off.contains("Screenshots are turned off"), "{off}");
        let valid = text(channel.call(&demo(), "listTabs", &json!({})).await);
        assert!(valid.contains("Chrome is not connected"), "{valid}");
    }

    #[tokio::test]
    async fn another_project_than_the_session_owner_gets_the_no_session_error() {
        let tmp = tempfile::tempdir().unwrap();
        let channel = channel(tmp.path());
        let mut rx = link(&channel, 1);
        let pairing = PairingId::new([1; 16]);
        let session = channel.request_session(&pairing).unwrap().id;
        channel.event(
            &pairing,
            Some(&session),
            event(EventKind::TabAdded, "t1", Some("https://a.example")),
        );
        let text = |result: Value| result["content"][0]["text"].as_str().unwrap().to_string();
        let expected = text(error_result(&failure(ErrorCode::NoSession)));
        let other = caller("other", ScreenshotAccess::Enabled);
        for (tool, args) in [
            ("listTabs", json!({})),
            ("readPage", json!({"tabRef": "t1"})),
            ("screenshot", json!({"tabRef": "t1"})),
        ] {
            let result = channel.call(&other, tool, &args).await;
            assert_eq!(result["isError"], json!(true), "{tool}");
            assert_eq!(text(result), expected, "{tool}");
        }
        assert!(drain(&mut rx).is_empty(), "no op.call reaches the browser");
        assert_eq!(channel.status().session.unwrap().project, "demo");
    }

    fn session_with_tab(channel: &Channel) -> mpsc::UnboundedReceiver<LinkCommand> {
        let rx = link(channel, 1);
        let pairing = PairingId::new([1; 16]);
        let session = channel.request_session(&pairing).unwrap().id;
        channel.event(
            &pairing,
            Some(&session),
            event(EventKind::TabAdded, "t1", Some("https://a.example")),
        );
        rx
    }

    fn answer(
        mut rx: mpsc::UnboundedReceiver<LinkCommand>,
        outputs: Vec<OpOutput>,
    ) -> tokio::task::JoinHandle<Vec<OpCallBody>> {
        tokio::spawn(async move {
            let mut seen = Vec::new();
            let mut outputs = outputs.into_iter();
            while let Some(command) = rx.recv().await {
                if let LinkCommand::OpCall { body, reply, .. } = command {
                    seen.push(body);
                    let _ = reply.send(OpResultBody {
                        result: outputs.next(),
                        error: None,
                    });
                    if outputs.as_slice().is_empty() {
                        break;
                    }
                }
            }
            seen
        })
    }

    fn shot(tab: &str) -> OpOutput {
        OpOutput::Screenshot(ScreenshotOutput {
            tab: TabRef::new(tab).unwrap(),
            origin: Origin::new("https://a.example").unwrap(),
            image: JpegImage::new("_9j_2w").unwrap(),
            width: 4,
            height: 2,
            masked: 1,
        })
    }

    #[tokio::test]
    async fn read_page_sends_the_cursor_and_returns_the_next_one() {
        let tmp = tempfile::tempdir().unwrap();
        let channel = channel(tmp.path());
        let rx = session_with_tab(&channel);
        let answering = answer(
            rx,
            vec![OpOutput::ReadPage(ReadPageOutput {
                tab: TabRef::new("t1").unwrap(),
                origin: Origin::new("https://a.example").unwrap(),
                text: "part two".into(),
                cursor: Some(96_000),
                skipped_frames: vec![SkippedFrame {
                    origin: None,
                    reason: SkipReason::Unavailable,
                }],
            })],
        );
        let result = channel
            .call(
                &demo(),
                "readPage",
                &json!({"tabRef": "t1", "cursor": 48_000}),
            )
            .await;
        let sent = answering.await.unwrap();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].op, Op::ReadPage);
        assert_eq!(sent[0].cursor, Some(48_000));
        assert_eq!(result["structuredContent"]["text"], "part two");
        assert_eq!(result["structuredContent"]["cursor"], 96_000);
        assert_eq!(
            result["structuredContent"]["skippedFrames"],
            json!([{"origin": null, "reason": "unavailable"}])
        );
    }

    #[tokio::test]
    async fn a_screenshot_comes_back_as_image_content() {
        let tmp = tempfile::tempdir().unwrap();
        let channel = channel(tmp.path());
        let rx = session_with_tab(&channel);
        let answering = answer(rx, vec![shot("t1")]);
        let result = channel
            .call(
                &caller("demo", ScreenshotAccess::Enabled),
                "screenshot",
                &json!({"tabRef": "t1", "cursor": 5}),
            )
            .await;
        let sent = answering.await.unwrap();
        assert_eq!(sent[0].op, Op::Screenshot);
        assert_eq!(sent[0].cursor, None);
        assert!(result.get("isError").is_none(), "{result}");
        assert_eq!(result["structuredContent"]["maskedAreas"], 1);
        assert_eq!(result["content"][1]["type"], "image");
        assert_eq!(result["content"][1]["data"], "/9j/2w==");
    }

    #[tokio::test]
    async fn an_output_that_does_not_fit_the_call_is_internal() {
        let tmp = tempfile::tempdir().unwrap();
        let channel = channel(tmp.path());
        let rx = session_with_tab(&channel);
        let answering = answer(rx, vec![shot("t1"), shot("t2")]);
        let expected = error_result(&failure(ErrorCode::Internal));
        let read = channel
            .call(&demo(), "readPage", &json!({"tabRef": "t1"}))
            .await;
        assert_eq!(read, expected);
        let other_tab = channel
            .call(
                &caller("demo", ScreenshotAccess::Enabled),
                "screenshot",
                &json!({"tabRef": "t1"}),
            )
            .await;
        assert_eq!(other_tab, expected);
        answering.await.unwrap();
    }

    #[tokio::test]
    async fn a_screenshot_that_is_off_never_reaches_the_browser() {
        let tmp = tempfile::tempdir().unwrap();
        let channel = channel(tmp.path());
        let mut rx = session_with_tab(&channel);
        for (access, code) in [
            (ScreenshotAccess::Disabled, ErrorCode::ScreenshotDisabled),
            (
                ScreenshotAccess::BlockedByPiiPolicy,
                ErrorCode::ScreenshotBlockedByPiiPolicy,
            ),
        ] {
            let result = channel
                .call(
                    &caller("demo", access),
                    "screenshot",
                    &json!({"tabRef": "t1"}),
                )
                .await;
            assert_eq!(result, error_result(&failure(code)));
        }
        assert!(drain(&mut rx).is_empty(), "no op.call reaches the browser");
    }

    #[test]
    fn shutdown_closes_the_session_and_every_link() {
        let tmp = tempfile::tempdir().unwrap();
        let channel = channel(tmp.path());
        let mut first = link(&channel, 1);
        let mut second = link(&channel, 2);
        channel.request_session(&PairingId::new([1; 16])).unwrap();
        channel.shutdown();
        assert_eq!(drain(&mut first), ["session.close", "close"]);
        assert_eq!(drain(&mut second), ["close"]);
        assert!(!channel.status().connected);
    }
}

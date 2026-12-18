use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::Value;
use speedwave_browser_journal::{Event, Outcome, RevokedBy};
use speedwave_browser_policy::{
    closed_tab_output, decide, error_result, failure, list_tabs_output, read_page_output,
    screenshot_result, success_result, tab_output, Access, Arrival, Decision, Denial, Navigation,
    ProjectPolicy, Reach, ScreenshotAccess, Session, Tool,
};
use speedwave_browser_protocol::{
    instance_id, Body, EcdhKeyPair, ErrorCode, EventBody, EventKind, InstanceId, Level, Op,
    OpCallBody, OpOutput, OpResultBody, Origin, PairRevokeBody, PairingId, ProjectActiveBody,
    SessionCloseBody, SessionCloseReason, SessionId, SessionOpenBody, SessionPolicyBody,
    SitesPolicy, TabRef, INSTANCE_PURPOSE,
};
use tokio::sync::{mpsc, oneshot, OwnedSemaphorePermit, Semaphore};
use zeroize::Zeroizing;

use super::journal::Journal;
use super::pairing::{ConfirmError, PairingRecord, PairingStore, PairingWindows, StartError};

const MAX_CONNECTIONS: usize = 8;
pub(super) const OP_TIMEOUT: Duration = Duration::from_secs(30);

pub(super) type InstallSecret =
    Arc<dyn Fn(&str, &[u8]) -> Result<Zeroizing<[u8; 32]>, String> + Send + Sync>;

pub(super) type NerGate = Arc<dyn Fn(&str) -> bool + Send + Sync>;

pub(super) type PolicyOf = Arc<dyn Fn(&str) -> ProjectPolicy + Send + Sync>;

pub(super) type ApproveSite = Arc<dyn Fn(&str, &Origin) -> bool + Send + Sync>;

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
    browse: bool,
}

struct OpenSession {
    session: Session,
    policy: ProjectPolicy,
    level: Level,
    stopped: bool,
}

#[derive(Default)]
struct State {
    active: Option<String>,
    enabled: BTreeSet<String>,
    links: HashMap<PairingId, Link>,
    sessions: HashMap<PairingId, OpenSession>,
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
    pub(crate) connected: bool,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub(crate) struct SessionView {
    pub(crate) pairing_id: String,
    pub(crate) project: String,
    pub(crate) tabs: usize,
    pub(crate) stopped: bool,
}

pub(super) struct ChannelStatus {
    pub(super) pairing: PairingWindowView,
    pub(super) connected: Vec<PairingId>,
    pub(super) sessions: Vec<SessionView>,
}

type Closed = (String, SessionId, SessionCloseReason);

pub(super) struct SessionGrant {
    pub(super) id: SessionId,
    pub(super) project: String,
    pub(super) level: Level,
    pub(super) sites: SitesPolicy,
    pub(super) replaced: Option<SessionId>,
}

struct CallDone {
    result: Value,
    tab: Option<TabRef>,
    origin: Option<Origin>,
}

type CallFailed = (Denial, Option<TabRef>, Option<Origin>);

pub(super) struct Hooks {
    pub(super) ner_gate: NerGate,
    pub(super) policy_of: PolicyOf,
    pub(super) approve_site: ApproveSite,
}

pub(super) struct Channel {
    secret: InstallSecret,
    ner_gate: NerGate,
    policy_of: PolicyOf,
    approve_site: ApproveSite,
    journal: Journal,
    store: PairingStore,
    state: Mutex<State>,
    connections: Arc<Semaphore>,
    next_conn: AtomicU64,
}

impl Channel {
    pub(super) fn new(browser_dir: PathBuf, secret: InstallSecret, hooks: Hooks) -> Arc<Self> {
        Arc::new(Self {
            secret,
            ner_gate: hooks.ner_gate,
            policy_of: hooks.policy_of,
            approve_site: hooks.approve_site,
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

    pub(super) fn set_projects(&self, active: Option<String>, enabled: BTreeSet<String>) {
        let closed = {
            let mut state = self.lock();
            let before = serving_project(&state).ok();
            state.active = active;
            state.enabled = enabled;
            if serving_project(&state).ok() != before {
                for link in state.links.values() {
                    announce_project(&state, link);
                }
            }
            let disabled: Vec<PairingId> = state
                .sessions
                .iter()
                .filter(|(_, open)| !state.enabled.contains(open.session.project()))
                .map(|(pairing, _)| *pairing)
                .collect();
            disabled
                .iter()
                .filter_map(|pairing| {
                    close_session_locked(
                        &mut state,
                        pairing,
                        SessionCloseReason::IntegrationDisabled,
                    )
                })
                .collect::<Vec<_>>()
        };
        self.journal_closed(closed);
        self.refresh_policies();
    }

    pub(super) fn refresh_policies(&self) {
        let projects: BTreeSet<String> = self
            .lock()
            .sessions
            .values()
            .map(|open| open.session.project().to_string())
            .collect();
        for project in projects {
            self.refresh(&project, false);
        }
    }

    fn refresh(&self, project: &str, always: bool) -> ProjectPolicy {
        let policy = (self.policy_of)(project);
        let mut state = self.lock();
        let State {
            sessions, links, ..
        } = &mut *state;
        for (pairing, open) in sessions
            .iter_mut()
            .filter(|(_, open)| open.session.project() == project)
        {
            let link = links.get(pairing);
            let (level, sites) = policy.wire(link.is_some_and(|l| l.browse));
            let changed = level != open.level || sites != open.policy.wire(false).1;
            open.policy = policy.clone();
            open.level = level;
            if let Some(link) = link.filter(|_| changed || always) {
                let _ = link.tx.send(LinkCommand::Send {
                    body: Body::SessionPolicy(SessionPolicyBody { level, sites }),
                    session: Some(open.session.id().clone()),
                });
            }
        }
        policy
    }

    pub(super) fn shutdown(&self) {
        let closed = {
            let mut state = self.lock();
            let pairings: Vec<PairingId> = state.sessions.keys().copied().collect();
            let closed: Vec<Closed> = pairings
                .iter()
                .filter_map(|pairing| {
                    close_session_locked(&mut state, pairing, SessionCloseReason::Shutdown)
                })
                .collect();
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
            let closed = close_session_locked(&mut state, id, SessionCloseReason::Closed);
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
        browse: bool,
        lost_sessions: &[SessionId],
    ) {
        let closed = {
            let mut state = self.lock();
            let link = Link { conn, tx, browse };
            announce_project(&state, &link);
            if let Some(older) = state.links.insert(pairing, link) {
                let _ = older.tx.send(LinkCommand::Close);
            }
            let lost = state
                .sessions
                .get(&pairing)
                .is_some_and(|open| lost_sessions.contains(open.session.id()));
            if lost {
                close_session_locked(&mut state, &pairing, SessionCloseReason::Closed)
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

    pub(super) fn request_session(
        &self,
        pairing: &PairingId,
        shown: &str,
    ) -> Result<SessionGrant, ErrorCode> {
        let (grant, closed) = {
            let mut state = self.lock();
            let project = serving_project(&state)?;
            if project != shown {
                return Err(ErrorCode::NoProject);
            }
            let mut closed = take_over(&mut state, pairing, &project)?;
            let browse = state.links.get(pairing).is_some_and(|l| l.browse);
            let (id, open) = new_session(&project, (self.policy_of)(&project), browse)?;
            let level = open.level;
            let sites = open.policy.wire(browse).1;
            let replaced = state.sessions.insert(*pairing, open).map(|old| {
                (
                    old.session.project().to_string(),
                    old.session.id().clone(),
                    SessionCloseReason::Closed,
                )
            });
            let grant = SessionGrant {
                id,
                project,
                level,
                sites,
                replaced: replaced.as_ref().map(|(_, id, _)| id.clone()),
            };
            closed.extend(replaced);
            (grant, closed)
        };
        self.journal_closed(closed);
        self.journal_opened(&grant.project, &grant.id);
        Ok(grant)
    }

    pub(super) fn open_session(&self, pairing: &PairingId) -> Result<(), ErrorCode> {
        let (project, id, closed) = {
            let mut state = self.lock();
            if !state.links.contains_key(pairing) {
                return Err(ErrorCode::BrowserNotConnected);
            }
            let project = serving_project(&state)?;
            if let Some(own) = state.sessions.get(pairing) {
                return if own.session.project() == project {
                    Ok(())
                } else {
                    Err(ErrorCode::SessionBusy)
                };
            }
            let closed = take_over(&mut state, pairing, &project)?;
            let browse = state.links.get(pairing).is_some_and(|l| l.browse);
            let (id, open) = new_session(&project, (self.policy_of)(&project), browse)?;
            let body = Body::SessionOpen(SessionOpenBody {
                project_label: project.clone(),
                level: open.level,
                sites: open.policy.wire(browse).1,
            });
            state.sessions.insert(*pairing, open);
            if let Some(link) = state.links.get(pairing) {
                let _ = link.tx.send(LinkCommand::Send {
                    body,
                    session: Some(id.clone()),
                });
            }
            (project, id, closed)
        };
        self.journal_closed(closed);
        self.journal_opened(&project, &id);
        log::info!("browser session opened from Desktop");
        Ok(())
    }

    pub(super) fn end_session(&self, pairing: &PairingId) -> bool {
        let closed = close_session_locked(&mut self.lock(), pairing, SessionCloseReason::Ended);
        let ended = closed.is_some();
        self.journal_closed(closed);
        ended
    }

    pub(super) fn extension_closed(
        &self,
        pairing: &PairingId,
        session: Option<&SessionId>,
        reason: SessionCloseReason,
    ) {
        let closed = {
            let mut state = self.lock();
            let owned = state
                .sessions
                .get(pairing)
                .is_some_and(|open| Some(open.session.id()) == session);
            if !owned {
                log::debug!("browser session.close for a session Desktop does not hold");
                return;
            }
            state.sessions.remove(pairing).map(|open| {
                (
                    open.session.project().to_string(),
                    open.session.id().clone(),
                    reason,
                )
            })
        };
        self.journal_closed(closed);
    }

    pub(super) fn event(&self, pairing: &PairingId, session: Option<&SessionId>, event: EventBody) {
        if let (EventKind::SiteApproved, Some(origin)) = (event.kind, &event.origin) {
            self.site_approved(pairing, session, origin);
            return;
        }
        let record = {
            let mut state = self.lock();
            let Some(open) = state
                .sessions
                .get_mut(pairing)
                .filter(|o| Some(o.session.id()) == session)
            else {
                log::debug!(
                    "browser event {} outside the open session",
                    event.kind.as_str()
                );
                return;
            };
            let project = open.session.project().to_string();
            let held = |open: &OpenSession, tab: &TabRef| open.session.tab(tab).is_some();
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
                    let navigation = open
                        .session
                        .navigate(&tab, origin, open.level, &open.policy);
                    (navigation == Navigation::Dropped).then_some(Event::TabRemoved { tab })
                }
                (EventKind::DownloadBlocked, tab, _) => Some(Event::DownloadBlocked { tab }),
                (EventKind::TabPaused, Some(tab), _) if held(open, &tab) => {
                    Some(Event::TabPaused {
                        tab,
                        reason: ErrorCode::BlockedByOtherExtension,
                        blocker: event.blocker,
                    })
                }
                (EventKind::TabResumed, Some(tab), _) if held(open, &tab) => {
                    Some(Event::TabResumed { tab })
                }
                (EventKind::Stop, ..) if !open.stopped => {
                    open.stopped = true;
                    Some(Event::SessionStopped {
                        session: open.session.id().clone(),
                    })
                }
                (EventKind::Resume, ..) if open.stopped => {
                    open.stopped = false;
                    Some(Event::SessionResumed {
                        session: open.session.id().clone(),
                    })
                }
                _ => None,
            };
            recorded.map(|event| (project, event))
        };
        if let Some((project, event)) = record {
            self.journal_project(&project, event);
        }
    }

    fn site_approved(&self, pairing: &PairingId, session: Option<&SessionId>, origin: &Origin) {
        let project = self
            .lock()
            .sessions
            .get(pairing)
            .filter(|open| Some(open.session.id()) == session)
            .map(|open| open.session.project().to_string());
        let Some(project) = project else {
            log::debug!("browser site approval outside the open session");
            return;
        };
        if (self.approve_site)(&project, origin) {
            log::info!("browser site added to the allowlist from an approval");
        }
        self.journal_project(
            &project,
            Event::SiteApproved {
                origin: origin.clone(),
            },
        );
        self.refresh(&project, true);
    }

    pub(super) async fn call(&self, caller: &Caller, tool: &str, args: &Value) -> Value {
        let project = caller.project.as_str();
        if self.journal.ready(project).is_err() {
            return error_result(&failure(ErrorCode::AuditUnavailable));
        }
        let (outcome, tab, origin, result) = match self.call_inner(caller, tool, args).await {
            Ok(done) => (Outcome::Ok, done.tab, done.origin, done.result),
            Err((denial, tab, origin)) => (
                Outcome::Error(denial.code),
                tab,
                origin,
                error_result(&denial),
            ),
        };
        let recorded = self.journal.project(
            project,
            Event::ToolCall {
                tool: Tool::from_name(tool).map(Tool::op),
                tab,
                origin,
                outcome,
            },
        );
        match recorded {
            Ok(()) => result,
            Err(_) => error_result(&failure(ErrorCode::AuditUnavailable)),
        }
    }

    async fn call_inner(
        &self,
        caller: &Caller,
        tool: &str,
        args: &Value,
    ) -> Result<CallDone, CallFailed> {
        let project = caller.project.as_str();
        let active = self.lock().active.as_deref() == Some(project);
        if !active && (self.ner_gate)(project) {
            return Err((failure(ErrorCode::ProjectNotActive), None, None));
        }
        let policy = self.refresh(project, false);
        let (tx, session_id, body, origin) = {
            let state = self.lock();
            let held = state
                .sessions
                .iter()
                .find(|(_, o)| o.session.project() == project);
            let reach = match held {
                Some((pairing, open)) if state.links.contains_key(pairing) => {
                    Reach::Session(&open.session)
                }
                Some(_) => Reach::NotConnected,
                None if state.links.is_empty() => Reach::NotConnected,
                None if state
                    .links
                    .keys()
                    .all(|pairing| state.sessions.contains_key(pairing)) =>
                {
                    Reach::Busy
                }
                None => Reach::NoSession,
            };
            let access = Access {
                screenshot: caller.screenshot,
                policy: &policy,
            };
            match decide(tool, args, reach, access) {
                Decision::Deny(denial) => return Err((denial, None, None)),
                Decision::Allow(body) => {
                    let Some((link, open)) = held
                        .and_then(|(pairing, open)| state.links.get(pairing).map(|l| (l, open)))
                    else {
                        return Err((failure(ErrorCode::NoSession), None, None));
                    };
                    let origin = body
                        .tab
                        .as_ref()
                        .and_then(|t| open.session.tab(t))
                        .map(|t| t.origin.clone());
                    if open.stopped {
                        return Err((failure(ErrorCode::StoppedByUser), body.tab, origin));
                    }
                    (link.tx.clone(), open.session.id().clone(), body, origin)
                }
            }
        };
        let op = body.op;
        let tab = body.tab.clone();
        let (reply, answer) = oneshot::channel();
        let sent = tx.send(LinkCommand::OpCall {
            body,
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
                    .sessions
                    .values()
                    .find(|o| o.session.project() == project)
                else {
                    return Err(failed(ErrorCode::NoSession));
                };
                success_result(list_tabs_output(&list.tabs, &open.session))
            }
            (None, Some(OpOutput::ReadPage(page)))
                if op == Op::ReadPage && Some(&page.tab) == tab.as_ref() =>
            {
                self.arrive(project, op, &page.tab, &page.origin)
                    .map_err(failed)?;
                return Ok(CallDone {
                    result: success_result(read_page_output(&page)),
                    tab: Some(page.tab),
                    origin: Some(page.origin),
                });
            }
            (None, Some(OpOutput::Screenshot(shot)))
                if op == Op::Screenshot && Some(&shot.tab) == tab.as_ref() =>
            {
                self.arrive(project, op, &shot.tab, &shot.origin)
                    .map_err(failed)?;
                return Ok(CallDone {
                    result: screenshot_result(&shot).map_err(failed)?,
                    tab: Some(shot.tab),
                    origin: Some(shot.origin),
                });
            }
            (None, Some(OpOutput::Tab(reached)))
                if matches!(op, Op::Navigate | Op::OpenTab | Op::Scroll)
                    && (op == Op::OpenTab || Some(&reached.tab) == tab.as_ref()) =>
            {
                self.arrive(project, op, &reached.tab, &reached.origin)
                    .map_err(failed)?;
                return Ok(CallDone {
                    result: success_result(tab_output(&reached)),
                    tab: Some(reached.tab),
                    origin: Some(reached.origin),
                });
            }
            (None, Some(OpOutput::ClosedTab(closed)))
                if op == Op::CloseTab && Some(&closed.tab) == tab.as_ref() =>
            {
                self.drop_tab(project, &closed.tab);
                success_result(closed_tab_output(&closed.tab))
            }
            _ => return Err(failed(ErrorCode::Internal)),
        };
        Ok(CallDone {
            result,
            tab,
            origin,
        })
    }

    fn arrive(
        &self,
        project: &str,
        op: Op,
        tab: &TabRef,
        origin: &Origin,
    ) -> Result<(), ErrorCode> {
        let arrival = self
            .lock()
            .sessions
            .values_mut()
            .find(|o| o.session.project() == project)
            .map(|open| open.session.arrive(op, tab, origin.clone(), &open.policy))
            .unwrap_or(Arrival::Refused {
                code: ErrorCode::NoSession,
                removed: false,
            });
        match arrival {
            Arrival::Kept => Ok(()),
            Arrival::Refused { code, removed } => {
                if removed {
                    self.journal_project(project, Event::TabRemoved { tab: tab.clone() });
                }
                Err(code)
            }
        }
    }

    fn drop_tab(&self, project: &str, tab: &TabRef) {
        let removed = self
            .lock()
            .sessions
            .values_mut()
            .find(|o| o.session.project() == project)
            .is_some_and(|open| open.session.remove_tab(tab));
        if removed {
            self.journal_project(project, Event::TabRemoved { tab: tab.clone() });
        }
    }

    pub(super) fn status(&self) -> ChannelStatus {
        let mut state = self.lock();
        let remaining = state.pairing.remaining(Instant::now());
        let mut sessions: Vec<SessionView> = state
            .sessions
            .iter()
            .map(|(pairing, open)| SessionView {
                pairing_id: pairing.to_text(),
                project: open.session.project().to_string(),
                tabs: open.session.tabs().count(),
                stopped: open.stopped,
            })
            .collect();
        sessions.sort_by(|a, b| a.project.cmp(&b.project));
        ChannelStatus {
            pairing: PairingWindowView {
                pending: remaining.is_some(),
                expires_in_s: remaining.map_or(0, |r| r.as_secs()),
                unpacked: state
                    .pairing
                    .offered_origin()
                    .is_some_and(speedwave_browser_protocol::is_unpacked_origin),
            },
            connected: state.links.keys().copied().collect(),
            sessions,
        }
    }

    fn journal_opened(&self, project: &str, id: &SessionId) {
        self.journal_project(
            project,
            Event::SessionOpened {
                session: id.clone(),
            },
        );
    }

    fn journal_closed(&self, closed: impl IntoIterator<Item = Closed>) {
        for (project, session, reason) in closed {
            self.journal_project(&project, Event::SessionClosed { session, reason });
        }
    }

    fn journal_project(&self, project: &str, event: Event) {
        if self.journal.project(project, event).is_err() {
            log::warn!("a browser session record could not be written to the audit");
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

pub(super) fn pairing_view(record: &PairingRecord, connected: bool) -> PairingView {
    PairingView {
        pairing_id: record.pairing_id.to_text(),
        label: record.label.clone(),
        browser: format!("{} {}", record.browser.brand.as_str(), record.browser.major),
        created: record.created.clone(),
        last_seen: record.last_seen.clone(),
        connected,
    }
}

fn serving_project(state: &State) -> Result<String, ErrorCode> {
    state
        .active
        .clone()
        .filter(|project| state.enabled.contains(project))
        .ok_or(ErrorCode::NoProject)
}

fn announce_project(state: &State, link: &Link) {
    let _ = link.tx.send(LinkCommand::Send {
        body: Body::ProjectActive(ProjectActiveBody {
            project_label: serving_project(state).ok(),
        }),
        session: None,
    });
}

fn close_session_locked(
    state: &mut State,
    pairing: &PairingId,
    reason: SessionCloseReason,
) -> Option<Closed> {
    let open = state.sessions.remove(pairing)?;
    let id = open.session.id().clone();
    if let Some(link) = state.links.get(pairing) {
        let _ = link.tx.send(LinkCommand::Send {
            body: Body::SessionClose(SessionCloseBody { reason }),
            session: Some(id.clone()),
        });
    }
    Some((open.session.project().to_string(), id, reason))
}

fn take_over(
    state: &mut State,
    pairing: &PairingId,
    project: &str,
) -> Result<Vec<Closed>, ErrorCode> {
    let others: Vec<PairingId> = state
        .sessions
        .iter()
        .filter(|(other, open)| *other != pairing && open.session.project() == project)
        .map(|(other, _)| *other)
        .collect();
    if others.iter().any(|other| state.links.contains_key(other)) {
        return Err(ErrorCode::SessionBusy);
    }
    Ok(others
        .iter()
        .filter_map(|other| close_session_locked(state, other, SessionCloseReason::Closed))
        .collect())
}

fn new_session(
    project: &str,
    policy: ProjectPolicy,
    browse: bool,
) -> Result<(SessionId, OpenSession), ErrorCode> {
    let id = SessionId::new(format!("s{}", uuid::Uuid::new_v4().simple()))
        .map_err(|_| ErrorCode::Internal)?;
    let open = OpenSession {
        session: Session::new(id.clone(), project),
        level: policy.wire(browse).0,
        policy,
        stopped: false,
    };
    Ok((id, open))
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "test assertions may unwrap freely")]
pub(super) mod tests {
    use super::*;
    use crate::browser::journal::test_support::{audit_text, block_audit};
    use crate::browser::pairing::tests::record;
    use serde_json::json;
    use speedwave_browser_policy::{BrowserLevel, BrowserSettings, SiteRule};
    use speedwave_browser_protocol::{
        ClosedTabOutput, ExtensionId, JpegImage, ReadPageOutput, ScreenshotOutput, SitesMode,
        SkipReason, SkippedFrame, TabOutput,
    };
    use std::sync::Mutex as StdMutex;

    pub(in crate::browser) fn channel(tmp: &std::path::Path) -> Arc<Channel> {
        channel_with_ner(tmp, |_| false)
    }

    pub(in crate::browser) fn channel_with_ner(
        tmp: &std::path::Path,
        ner: fn(&str) -> bool,
    ) -> Arc<Channel> {
        channel_with(
            tmp,
            Hooks {
                ner_gate: Arc::new(ner),
                policy_of: Arc::new(|_: &str| ProjectPolicy::default()),
                approve_site: Arc::new(|_: &str, _: &Origin| false),
            },
        )
    }

    fn channel_with(tmp: &std::path::Path, hooks: Hooks) -> Arc<Channel> {
        let channel = Channel::new(
            tmp.join("browser"),
            crate::browser::install_secret(tmp),
            hooks,
        );
        channel.set_projects(Some("demo".into()), projects(&["demo", "other"]));
        channel
    }

    fn projects(names: &[&str]) -> BTreeSet<String> {
        names.iter().map(|name| (*name).to_string()).collect()
    }

    fn pairing(id: u8) -> PairingId {
        PairingId::new([id; 16])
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
        let (tx, mut rx) = mpsc::unbounded_channel();
        channel.attach_link(pairing(id), u64::from(id), tx, true, &[]);
        assert_eq!(drain(&mut rx), ["project.active"]);
        rx
    }

    fn event(kind: EventKind, tab: &str, origin: Option<&str>) -> EventBody {
        EventBody {
            kind,
            tab: Some(TabRef::new(tab).unwrap()),
            origin: origin.map(|o| Origin::new(o).unwrap()),
            title: None,
            blocker: None,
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

    fn audit(tmp: &std::path::Path, project: &str) -> String {
        audit_text(&tmp.join("browser"), project)
    }

    fn text(result: &Value) -> String {
        result["content"][0]["text"].as_str().unwrap().to_string()
    }

    fn refusal(code: ErrorCode) -> String {
        text(&error_result(&failure(code)))
    }

    fn sessions(channel: &Channel) -> Vec<(String, String, usize, bool)> {
        channel
            .status()
            .sessions
            .into_iter()
            .map(|s| (s.pairing_id, s.project, s.tabs, s.stopped))
            .collect()
    }

    #[test]
    fn a_session_needs_an_active_project_with_the_integration_on() {
        let tmp = tempfile::tempdir().unwrap();
        let channel = channel(tmp.path());
        channel.set_projects(None, projects(&["demo"]));
        assert_eq!(
            channel.request_session(&pairing(1), "demo").err(),
            Some(ErrorCode::NoProject)
        );
        channel.set_projects(Some("off".into()), projects(&["demo"]));
        assert_eq!(
            channel.request_session(&pairing(1), "off").err(),
            Some(ErrorCode::NoProject)
        );
        channel.set_projects(Some("demo".into()), projects(&["demo"]));
        assert_eq!(
            channel.request_session(&pairing(1), "other").err(),
            Some(ErrorCode::NoProject),
            "the panel showed another project than the one Desktop would open"
        );
        let grant = channel.request_session(&pairing(1), "demo").unwrap();
        assert_eq!(grant.project, "demo");
        assert_eq!(grant.level, Level::View);
        assert_eq!(grant.replaced, None);
    }

    fn announced(rx: &mut mpsc::UnboundedReceiver<LinkCommand>) -> Vec<Option<String>> {
        let mut seen = Vec::new();
        while let Ok(command) = rx.try_recv() {
            if let LinkCommand::Send {
                body: Body::ProjectActive(active),
                session: None,
            } = command
            {
                seen.push(active.project_label);
            }
        }
        seen
    }

    #[test]
    fn every_link_hears_the_project_a_panel_session_would_get() {
        let tmp = tempfile::tempdir().unwrap();
        let channel = channel(tmp.path());
        let attach = |id: u8| {
            let (tx, rx) = mpsc::unbounded_channel();
            channel.attach_link(pairing(id), u64::from(id), tx, true, &[]);
            rx
        };
        let mut one = attach(1);
        assert_eq!(announced(&mut one), [Some("demo".to_string())]);
        let mut two = attach(2);
        assert_eq!(announced(&mut two), [Some("demo".to_string())]);
        channel.set_projects(Some("demo".into()), projects(&["demo", "other"]));
        assert!(announced(&mut one).is_empty(), "nothing changed");
        channel.set_projects(Some("other".into()), projects(&["demo", "other"]));
        channel.set_projects(Some("other".into()), projects(&["demo"]));
        channel.set_projects(None, projects(&["demo"]));
        channel.set_projects(Some("demo".into()), projects(&["demo"]));
        assert_eq!(
            announced(&mut one),
            [Some("other".to_string()), None, Some("demo".to_string())]
        );
        assert_eq!(announced(&mut two).len(), 3);
    }

    #[test]
    fn each_profile_holds_its_own_session_and_a_project_only_one() {
        let tmp = tempfile::tempdir().unwrap();
        let channel = channel(tmp.path());
        let _one = link(&channel, 1);
        channel.request_session(&pairing(1), "demo").unwrap();
        assert_eq!(
            channel.request_session(&pairing(2), "demo").err(),
            Some(ErrorCode::SessionBusy),
            "the active project already has a session in another profile"
        );
        channel.set_projects(Some("other".into()), projects(&["demo", "other"]));
        let second = channel.request_session(&pairing(2), "other").unwrap();
        assert_eq!(second.project, "other");
        assert_eq!(
            sessions(&channel),
            vec![
                (pairing(1).to_text(), "demo".into(), 0, false),
                (pairing(2).to_text(), "other".into(), 0, false),
            ]
        );
    }

    #[test]
    fn a_session_of_a_disconnected_profile_gives_way_to_another_profile() {
        let tmp = tempfile::tempdir().unwrap();
        let channel = channel(tmp.path());
        let _one = link(&channel, 1);
        let stale = channel.request_session(&pairing(1), "demo").unwrap().id;
        channel.detach_link(&pairing(1), 1);
        let _two = link(&channel, 2);
        channel.request_session(&pairing(2), "demo").unwrap();
        assert_eq!(
            sessions(&channel),
            vec![(pairing(2).to_text(), "demo".into(), 0, false)]
        );
        assert!(audit(tmp.path(), "demo").contains(&format!(
            "\"kind\":\"session.closed\",\"session\":\"{}\",\"reason\":\"closed\"",
            stale.as_str()
        )));

        channel.detach_link(&pairing(2), 2);
        let mut three = link(&channel, 3);
        channel.open_session(&pairing(3)).unwrap();
        assert_eq!(sessions(&channel)[0].0, pairing(3).to_text());
        assert_eq!(drain(&mut three), ["session.open"]);
    }

    #[test]
    fn the_pairing_of_an_open_session_replaces_it_on_a_new_request() {
        let tmp = tempfile::tempdir().unwrap();
        let channel = channel(tmp.path());
        let mut rx = link(&channel, 1);
        let first = channel.request_session(&pairing(1), "demo").unwrap();
        let second = channel.request_session(&pairing(1), "demo").unwrap();
        assert_ne!(second.id, first.id);
        assert_eq!(second.replaced, Some(first.id));
        assert!(drain(&mut rx).is_empty());
        assert_eq!(sessions(&channel).len(), 1);
        assert_eq!(
            audit(tmp.path(), "demo")
                .matches("\"kind\":\"session.closed\"")
                .count(),
            1
        );
    }

    #[test]
    fn desktop_opens_a_session_on_a_connected_profile_for_the_active_project() {
        let tmp = tempfile::tempdir().unwrap();
        let channel = channel(tmp.path());
        assert_eq!(
            channel.open_session(&pairing(1)),
            Err(ErrorCode::BrowserNotConnected)
        );
        let mut rx = link(&channel, 1);
        channel.open_session(&pairing(1)).unwrap();
        let Ok(LinkCommand::Send {
            body: Body::SessionOpen(open),
            session: Some(id),
        }) = rx.try_recv()
        else {
            panic!("expected an unsolicited session.open");
        };
        assert_eq!(open.project_label, "demo");
        assert_eq!(open.level, Level::View);
        channel.open_session(&pairing(1)).unwrap();
        assert!(drain(&mut rx).is_empty(), "a second open changes nothing");
        assert!(audit(tmp.path(), "demo").contains(&format!(
            "\"kind\":\"session.opened\",\"session\":\"{}\"",
            id.as_str()
        )));
    }

    #[test]
    fn desktop_open_is_session_busy_both_ways() {
        let tmp = tempfile::tempdir().unwrap();
        let channel = channel(tmp.path());
        let _one = link(&channel, 1);
        let mut two = link(&channel, 2);
        channel.open_session(&pairing(1)).unwrap();
        assert_eq!(
            channel.open_session(&pairing(2)),
            Err(ErrorCode::SessionBusy),
            "the project holds a session elsewhere"
        );
        channel.set_projects(Some("other".into()), projects(&["demo", "other"]));
        assert_eq!(
            channel.open_session(&pairing(1)),
            Err(ErrorCode::SessionBusy),
            "the profile holds a session of another project"
        );
        assert_eq!(drain(&mut two), ["project.active"]);
        channel.set_projects(None, projects(&["demo", "other"]));
        assert_eq!(channel.open_session(&pairing(2)), Err(ErrorCode::NoProject));
    }

    #[test]
    fn desktop_ends_a_session_and_tells_the_profile() {
        let tmp = tempfile::tempdir().unwrap();
        let channel = channel(tmp.path());
        let mut rx = link(&channel, 1);
        let id = channel.request_session(&pairing(1), "demo").unwrap().id;
        assert!(channel.end_session(&pairing(1)));
        let Ok(LinkCommand::Send {
            body: Body::SessionClose(close),
            session: Some(closed),
        }) = rx.try_recv()
        else {
            panic!("expected session.close");
        };
        assert_eq!(close.reason, SessionCloseReason::Ended);
        assert_eq!(closed, id);
        assert!(!channel.end_session(&pairing(1)));
        assert!(sessions(&channel).is_empty());
        assert!(audit(tmp.path(), "demo").contains("\"reason\":\"ended\""));
    }

    #[test]
    fn desktop_ends_the_session_of_a_disconnected_profile() {
        let tmp = tempfile::tempdir().unwrap();
        let channel = channel(tmp.path());
        channel.request_session(&pairing(1), "demo").unwrap();
        assert!(channel.end_session(&pairing(1)));
        let _two = link(&channel, 2);
        assert!(channel.request_session(&pairing(2), "demo").is_ok());
    }

    #[test]
    fn the_extension_ends_its_own_session_only() {
        let tmp = tempfile::tempdir().unwrap();
        let channel = channel(tmp.path());
        let mut rx = link(&channel, 1);
        let id = channel.request_session(&pairing(1), "demo").unwrap().id;
        let stale = SessionId::new("s0").unwrap();
        channel.extension_closed(&pairing(1), Some(&stale), SessionCloseReason::Ended);
        channel.extension_closed(&pairing(2), Some(&id), SessionCloseReason::Ended);
        assert_eq!(sessions(&channel).len(), 1);
        channel.extension_closed(&pairing(1), Some(&id), SessionCloseReason::TabsClosed);
        assert!(sessions(&channel).is_empty());
        assert!(drain(&mut rx).is_empty(), "nothing is sent back");
        assert!(audit(tmp.path(), "demo").contains("\"reason\":\"tabs_closed\""));
    }

    #[test]
    fn events_add_move_and_remove_tabs_of_the_open_session_only() {
        let tmp = tempfile::tempdir().unwrap();
        let channel = channel(tmp.path());
        let session = channel.request_session(&pairing(1), "demo").unwrap().id;
        let tabs = || sessions(&channel)[0].2;
        channel.event(
            &pairing(1),
            Some(&session),
            event(EventKind::TabAdded, "t1", Some("https://a.example")),
        );
        channel.event(
            &pairing(1),
            Some(&session),
            event(EventKind::TabAdded, "t2", Some("https://b.example")),
        );
        assert_eq!(tabs(), 2);
        channel.event(
            &pairing(2),
            Some(&session),
            event(EventKind::TabRemoved, "t1", None),
        );
        channel.event(&pairing(1), None, event(EventKind::TabRemoved, "t1", None));
        assert_eq!(
            tabs(),
            2,
            "events of another pairing or without the session are ignored"
        );
        channel.event(
            &pairing(1),
            Some(&session),
            event(EventKind::NavNavigated, "t1", Some("https://a.example")),
        );
        assert_eq!(tabs(), 2, "a navigation within the origin keeps the tab");
        channel.event(
            &pairing(1),
            Some(&session),
            event(EventKind::NavNavigated, "t1", Some("https://c.example")),
        );
        assert_eq!(tabs(), 1, "a view session drops a tab that left its origin");
        channel.event(
            &pairing(1),
            Some(&session),
            event(EventKind::DebuggerDetached, "t2", None),
        );
        assert_eq!(tabs(), 0);
        let journal = audit(tmp.path(), "demo");
        assert_eq!(journal.matches("\"kind\":\"tab.added\"").count(), 2);
        assert_eq!(journal.matches("\"kind\":\"tab.removed\"").count(), 2);
    }

    #[test]
    fn pauses_stops_and_resumes_are_journaled_without_a_page_address() {
        let tmp = tempfile::tempdir().unwrap();
        let channel = channel(tmp.path());
        let session = channel.request_session(&pairing(1), "demo").unwrap().id;
        let on = |body: EventBody| channel.event(&pairing(1), Some(&session), body);
        on(event(EventKind::TabAdded, "t1", Some("https://a.example")));
        let blocker = ExtensionId::new("aeblfdkhhhdcdjpifhhbdiojplfjncoa").unwrap();
        on(EventBody {
            blocker: Some(blocker.clone()),
            ..event(EventKind::TabPaused, "t1", Some("https://a.example"))
        });
        on(event(EventKind::TabPaused, "t9", None));
        on(event(EventKind::TabResumed, "t1", None));
        on(EventBody {
            blocker: Some(blocker.clone()),
            ..event(EventKind::TabRemoved, "t9", None)
        });
        on(event(EventKind::Stop, "t1", None));
        assert!(sessions(&channel)[0].3, "the session shows as stopped");
        on(event(EventKind::Stop, "t1", None));
        on(event(EventKind::Resume, "t1", None));
        assert!(!sessions(&channel)[0].3);

        let journal = audit(tmp.path(), "demo");
        let paused: Vec<&str> = journal
            .lines()
            .filter(|l| l.contains("\"kind\":\"tab.paused\""))
            .collect();
        assert_eq!(
            paused.len(),
            1,
            "a tab outside the session is not journaled"
        );
        assert!(paused[0].contains("\"reason\":\"BLOCKED_BY_OTHER_EXTENSION\""));
        assert!(paused[0].contains(&format!("\"blocker\":\"{}\"", blocker.as_str())));
        assert!(!paused[0].contains("a.example"));
        assert_eq!(journal.matches("\"kind\":\"tab.resumed\"").count(), 1);
        assert_eq!(journal.matches("\"kind\":\"session.stopped\"").count(), 1);
        assert_eq!(journal.matches("\"kind\":\"session.resumed\"").count(), 1);
    }

    #[test]
    fn a_session_survives_a_change_of_the_active_project() {
        let tmp = tempfile::tempdir().unwrap();
        let channel = channel(tmp.path());
        let mut rx = link(&channel, 1);
        channel.request_session(&pairing(1), "demo").unwrap();
        channel.set_projects(Some("other".into()), projects(&["demo", "other"]));
        channel.set_projects(None, projects(&["demo", "other"]));
        assert_eq!(sessions(&channel).len(), 1);
        assert_eq!(drain(&mut rx), ["project.active", "project.active"]);
    }

    #[test]
    fn turning_a_project_s_integration_off_closes_its_session_only() {
        let tmp = tempfile::tempdir().unwrap();
        let channel = channel(tmp.path());
        let mut one = link(&channel, 1);
        let mut two = link(&channel, 2);
        channel.request_session(&pairing(1), "demo").unwrap();
        channel.set_projects(Some("other".into()), projects(&["demo", "other"]));
        channel.request_session(&pairing(2), "other").unwrap();
        channel.set_projects(Some("other".into()), projects(&["other"]));
        assert_eq!(drain(&mut one), ["project.active", "session.close"]);
        assert_eq!(drain(&mut two), ["project.active"]);
        assert_eq!(sessions(&channel).len(), 1);
        assert!(audit(tmp.path(), "demo").contains("\"reason\":\"integration_disabled\""));
    }

    #[test]
    fn a_reconnect_that_lost_the_session_closes_it() {
        let tmp = tempfile::tempdir().unwrap();
        let channel = channel(tmp.path());
        let _first = link(&channel, 1);
        let session = channel.request_session(&pairing(1), "demo").unwrap().id;
        let (tx, _second) = mpsc::unbounded_channel();
        channel.attach_link(pairing(1), 9, tx, true, &[session]);
        assert!(sessions(&channel).is_empty());
        channel.detach_link(&pairing(1), 1);
        assert_eq!(
            channel.status().connected,
            vec![pairing(1)],
            "an old connection cannot detach the new link"
        );
        channel.detach_link(&pairing(1), 9);
        assert!(channel.status().connected.is_empty());
    }

    #[test]
    fn a_desktop_revoke_tells_the_extension_and_closes_its_link() {
        let tmp = tempfile::tempdir().unwrap();
        let channel = channel(tmp.path());
        channel.store().add(record(1)).unwrap();
        let mut rx = link(&channel, 1);
        channel.request_session(&pairing(1), "demo").unwrap();
        assert!(channel.revoke(&pairing(1), RevokedBy::Desktop).unwrap());
        assert_eq!(drain(&mut rx), ["session.close", "pair.revoke", "close"]);
        assert!(channel.store().list().is_empty());
        assert!(!channel.revoke(&pairing(1), RevokedBy::Desktop).unwrap());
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
        let unknown = text(&channel.call(&demo(), "clickElement", &json!({})).await);
        assert!(
            unknown
                .contains("listTabs, readPage, screenshot, navigate, openTab, closeTab and scroll"),
            "{unknown}"
        );
        let missing = text(&channel.call(&demo(), "readPage", &json!({})).await);
        assert!(missing.starts_with("Error: Invalid tabRef."), "{missing}");
        let cursor = text(
            &channel
                .call(&demo(), "readPage", &json!({"tabRef": "t1", "cursor": -1}))
                .await,
        );
        assert!(cursor.starts_with("Error: Invalid cursor"), "{cursor}");
        let off = text(
            &channel
                .call(&demo(), "screenshot", &json!({"tabRef": "t1"}))
                .await,
        );
        assert!(off.contains("Screenshots are turned off"), "{off}");
        let valid = text(&channel.call(&demo(), "listTabs", &json!({})).await);
        assert!(valid.contains("Chrome is not connected"), "{valid}");
    }

    #[tokio::test]
    async fn a_project_is_session_busy_while_every_profile_serves_another_project() {
        let tmp = tempfile::tempdir().unwrap();
        let channel = channel(tmp.path());
        let mut one = link(&channel, 1);
        let session = channel.request_session(&pairing(1), "demo").unwrap().id;
        channel.event(
            &pairing(1),
            Some(&session),
            event(EventKind::TabAdded, "t1", Some("https://a.example")),
        );
        let other = caller("other", ScreenshotAccess::Enabled);
        for (tool, args) in [
            ("listTabs", json!({})),
            ("readPage", json!({"tabRef": "t1"})),
            ("screenshot", json!({"tabRef": "t1"})),
        ] {
            let result = channel.call(&other, tool, &args).await;
            assert_eq!(result["isError"], json!(true), "{tool}");
            assert_eq!(text(&result), refusal(ErrorCode::SessionBusy), "{tool}");
        }
        let _two = link(&channel, 2);
        let result = channel
            .call(
                &caller("other", ScreenshotAccess::Disabled),
                "listTabs",
                &json!({}),
            )
            .await;
        assert_eq!(
            text(&result),
            refusal(ErrorCode::NoSession),
            "a free profile means the user can add the tab"
        );
        assert!(drain(&mut one).is_empty(), "no op.call reaches the browser");
        assert!(audit(tmp.path(), "other").contains("\"outcome\":\"SESSION_BUSY\""));
    }

    #[tokio::test]
    async fn a_session_of_a_disconnected_profile_is_not_connected() {
        let tmp = tempfile::tempdir().unwrap();
        let channel = channel(tmp.path());
        let _other = link(&channel, 2);
        channel.request_session(&pairing(1), "demo").unwrap();
        let result = channel.call(&demo(), "listTabs", &json!({})).await;
        assert_eq!(text(&result), refusal(ErrorCode::BrowserNotConnected));
    }

    #[tokio::test]
    async fn a_cli_call_of_a_non_active_project_reaches_its_session() {
        let tmp = tempfile::tempdir().unwrap();
        let channel = channel(tmp.path());
        let mut rx = link(&channel, 1);
        channel.request_session(&pairing(1), "demo").unwrap();
        channel.set_projects(Some("other".into()), projects(&["demo", "other"]));
        assert_eq!(drain(&mut rx), ["project.active"]);
        let caller = Arc::clone(&channel);
        let call = tokio::spawn(async move { caller.call(&demo(), "listTabs", &json!({})).await });
        let Some(LinkCommand::OpCall { reply, .. }) = rx.recv().await else {
            panic!("expected op.call");
        };
        reply
            .send(OpResultBody {
                result: Some(OpOutput::ListTabs(
                    speedwave_browser_protocol::ListTabsOutput { tabs: Vec::new() },
                )),
                error: None,
            })
            .unwrap();
        let result = call.await.unwrap();
        assert_eq!(result["structuredContent"]["count"], 0);
    }

    #[tokio::test]
    async fn a_non_active_project_with_the_ner_detector_is_refused_before_any_op() {
        let tmp = tempfile::tempdir().unwrap();
        let channel = channel_with_ner(tmp.path(), |project| project == "demo");
        let mut rx = link(&channel, 1);
        channel.request_session(&pairing(1), "demo").unwrap();
        channel.set_projects(Some("other".into()), projects(&["demo", "other"]));
        let result = channel.call(&demo(), "listTabs", &json!({})).await;
        assert_eq!(text(&result), refusal(ErrorCode::ProjectNotActive));
        assert_eq!(drain(&mut rx), ["project.active"], "no op.call");
        assert!(audit(tmp.path(), "demo").contains("\"outcome\":\"PROJECT_NOT_ACTIVE\""));

        channel.set_projects(Some("demo".into()), projects(&["demo", "other"]));
        assert_eq!(drain(&mut rx), ["project.active"]);
        let caller = Arc::clone(&channel);
        let call = tokio::spawn(async move { caller.call(&demo(), "listTabs", &json!({})).await });
        assert!(
            matches!(rx.recv().await, Some(LinkCommand::OpCall { .. })),
            "the active project passes the gate"
        );
        call.abort();
    }

    #[tokio::test]
    async fn a_page_read_from_another_origin_drops_the_tab_and_returns_no_text() {
        let tmp = tempfile::tempdir().unwrap();
        let channel = channel(tmp.path());
        let mut rx = link(&channel, 1);
        let session = channel.request_session(&pairing(1), "demo").unwrap().id;
        channel.event(
            &pairing(1),
            Some(&session),
            event(EventKind::TabAdded, "t1", Some("https://a.example")),
        );
        let caller = Arc::clone(&channel);
        let call = tokio::spawn(async move {
            caller
                .call(&demo(), "readPage", &json!({"tabRef": "t1"}))
                .await
        });
        let Some(LinkCommand::OpCall { reply, .. }) = rx.recv().await else {
            panic!("expected op.call");
        };
        reply
            .send(OpResultBody {
                result: Some(OpOutput::ReadPage(
                    speedwave_browser_protocol::ReadPageOutput {
                        tab: TabRef::new("t1").unwrap(),
                        origin: Origin::new("https://b.example").unwrap(),
                        text: "SENTINEL-moved".into(),
                        cursor: None,
                        skipped_frames: Vec::new(),
                        frame_origins: Vec::new(),
                    },
                )),
                error: None,
            })
            .unwrap();
        let result = call.await.unwrap();
        assert_eq!(text(&result), refusal(ErrorCode::TabNotInSession));
        assert!(!result.to_string().contains("SENTINEL-moved"));
        assert_eq!(sessions(&channel)[0].2, 0, "the tab left the session");
        let journal = audit(tmp.path(), "demo");
        assert_eq!(journal.matches("\"kind\":\"tab.removed\"").count(), 1);
        assert!(journal.contains("\"outcome\":\"TAB_NOT_IN_SESSION\""));
        assert!(!journal.contains("b.example"));
    }

    #[tokio::test]
    async fn a_stopped_session_refuses_calls_before_any_op() {
        let tmp = tempfile::tempdir().unwrap();
        let channel = channel(tmp.path());
        let mut rx = link(&channel, 1);
        let session = channel.request_session(&pairing(1), "demo").unwrap().id;
        let on = |body: EventBody| channel.event(&pairing(1), Some(&session), body);
        on(event(EventKind::TabAdded, "t1", Some("https://a.example")));
        on(event(EventKind::Stop, "t1", None));
        for (tool, args) in [
            ("listTabs", json!({})),
            ("readPage", json!({"tabRef": "t1"})),
            ("screenshot", json!({"tabRef": "t1"})),
        ] {
            let result = channel
                .call(&caller("demo", ScreenshotAccess::Enabled), tool, &args)
                .await;
            assert_eq!(text(&result), refusal(ErrorCode::StoppedByUser), "{tool}");
        }
        assert!(drain(&mut rx).is_empty(), "no op.call goes out");
        assert!(audit(tmp.path(), "demo").contains("\"outcome\":\"STOPPED_BY_USER\""));
    }

    #[tokio::test]
    async fn a_blocked_audit_refuses_every_call_and_sends_no_op() {
        let tmp = tempfile::tempdir().unwrap();
        let channel = channel(tmp.path());
        let mut rx = link(&channel, 1);
        let session = channel.request_session(&pairing(1), "demo").unwrap().id;
        channel.event(
            &pairing(1),
            Some(&session),
            event(EventKind::TabAdded, "t1", Some("https://a.example")),
        );
        block_audit(&tmp.path().join("browser"), "demo");
        for (tool, args) in [
            ("listTabs", json!({})),
            ("readPage", json!({"tabRef": "t1"})),
            ("readPage", json!({})),
            ("clickElement", json!({})),
        ] {
            let result = channel.call(&demo(), tool, &args).await;
            assert_eq!(result["isError"], json!(true), "{tool}");
            assert_eq!(
                text(&result),
                refusal(ErrorCode::AuditUnavailable),
                "{tool}"
            );
        }
        assert!(drain(&mut rx).is_empty(), "no op.call goes out");
    }

    #[tokio::test]
    async fn a_record_that_cannot_be_written_after_the_op_replaces_the_result() {
        let tmp = tempfile::tempdir().unwrap();
        let channel = channel(tmp.path());
        let mut rx = link(&channel, 1);
        channel.request_session(&pairing(1), "demo").unwrap();
        let browser = tmp.path().join("browser");
        let caller = Arc::clone(&channel);
        let call = tokio::spawn(async move { caller.call(&demo(), "listTabs", &json!({})).await });
        let Some(LinkCommand::OpCall { reply, .. }) = rx.recv().await else {
            panic!("expected op.call");
        };
        block_audit(&browser, "demo");
        reply
            .send(OpResultBody {
                result: Some(OpOutput::ListTabs(
                    speedwave_browser_protocol::ListTabsOutput { tabs: Vec::new() },
                )),
                error: None,
            })
            .unwrap();
        let result = call.await.unwrap();
        assert_eq!(text(&result), refusal(ErrorCode::AuditUnavailable));
        assert!(result.get("structuredContent").is_none());
    }

    fn session_with_tab(channel: &Channel) -> mpsc::UnboundedReceiver<LinkCommand> {
        let rx = link(channel, 1);
        let pairing = PairingId::new([1; 16]);
        let session = channel.request_session(&pairing, "demo").unwrap().id;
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
                frame_origins: Vec::new(),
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
    async fn a_screenshot_from_another_origin_drops_the_tab_and_returns_no_image() {
        let tmp = tempfile::tempdir().unwrap();
        let channel = channel(tmp.path());
        let rx = session_with_tab(&channel);
        let moved = OpOutput::Screenshot(ScreenshotOutput {
            tab: TabRef::new("t1").unwrap(),
            origin: Origin::new("https://b.example").unwrap(),
            image: JpegImage::new("_9j_2w").unwrap(),
            width: 4,
            height: 2,
            masked: 0,
        });
        let answering = answer(rx, vec![moved]);
        let result = channel
            .call(
                &caller("demo", ScreenshotAccess::Enabled),
                "screenshot",
                &json!({"tabRef": "t1"}),
            )
            .await;
        answering.await.unwrap();
        assert_eq!(text(&result), refusal(ErrorCode::TabNotInSession));
        assert_eq!(result["content"].as_array().unwrap().len(), 1);
        assert_eq!(sessions(&channel)[0].2, 0, "the tab left the session");
        assert!(!audit(tmp.path(), "demo").contains("b.example"));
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
    fn shutdown_closes_every_session_and_every_link() {
        let tmp = tempfile::tempdir().unwrap();
        let channel = channel(tmp.path());
        let mut first = link(&channel, 1);
        let mut second = link(&channel, 2);
        channel.request_session(&pairing(1), "demo").unwrap();
        channel.set_projects(Some("other".into()), projects(&["demo", "other"]));
        channel.request_session(&pairing(2), "other").unwrap();
        channel.shutdown();
        assert_eq!(
            drain(&mut first),
            ["project.active", "session.close", "close"]
        );
        assert_eq!(
            drain(&mut second),
            ["project.active", "session.close", "close"]
        );
        assert!(channel.status().connected.is_empty());
        assert!(sessions(&channel).is_empty());
    }

    type Shared<T> = Arc<StdMutex<T>>;

    fn policy(level: BrowserLevel, sites: SitesMode, rules: &[&str]) -> ProjectPolicy {
        ProjectPolicy::new(
            &BrowserSettings {
                level,
                sites,
                allowlist: rules
                    .iter()
                    .map(|site| SiteRule {
                        site: (*site).into(),
                        build_urls: false,
                        trusted: false,
                    })
                    .collect(),
                ..BrowserSettings::default()
            },
            false,
        )
    }

    fn browse(rules: &[&str]) -> ProjectPolicy {
        policy(BrowserLevel::Browse, SitesMode::List, rules)
    }

    struct Browsing {
        channel: Arc<Channel>,
        policy: Shared<ProjectPolicy>,
        approvals: Shared<Vec<(String, String)>>,
    }

    fn browsing(tmp: &std::path::Path, start: ProjectPolicy, approve: bool) -> Browsing {
        let policy = Arc::new(StdMutex::new(start));
        let approvals = Arc::new(StdMutex::new(Vec::new()));
        let read = Arc::clone(&policy);
        let seen = Arc::clone(&approvals);
        let channel = channel_with(
            tmp,
            Hooks {
                ner_gate: Arc::new(|_: &str| false),
                policy_of: Arc::new(move |_: &str| read.lock().unwrap().clone()),
                approve_site: Arc::new(move |project: &str, origin: &Origin| {
                    seen.lock()
                        .unwrap()
                        .push((project.to_string(), origin.as_str().to_string()));
                    approve
                }),
            },
        );
        Browsing {
            channel,
            policy,
            approvals,
        }
    }

    fn browse_link(
        channel: &Channel,
        browse: bool,
    ) -> (mpsc::UnboundedReceiver<LinkCommand>, SessionId) {
        let (tx, mut rx) = mpsc::unbounded_channel();
        channel.attach_link(pairing(1), 1, tx, browse, &[]);
        assert_eq!(drain(&mut rx), ["project.active"]);
        let session = channel.request_session(&pairing(1), "demo").unwrap().id;
        channel.event(
            &pairing(1),
            Some(&session),
            event(EventKind::TabAdded, "t1", Some("https://a.example.com")),
        );
        (rx, session)
    }

    fn policies(rx: &mut mpsc::UnboundedReceiver<LinkCommand>) -> Vec<SessionPolicyBody> {
        let mut seen = Vec::new();
        while let Ok(command) = rx.try_recv() {
            if let LinkCommand::Send {
                body: Body::SessionPolicy(policy),
                ..
            } = command
            {
                seen.push(policy);
            }
        }
        seen
    }

    fn rules(sites: &SitesPolicy) -> Vec<&str> {
        sites.rules.iter().map(|r| r.as_str()).collect()
    }

    #[test]
    fn a_session_opens_at_browse_only_on_a_link_that_announced_it() {
        let tmp = tempfile::tempdir().unwrap();
        let b = browsing(tmp.path(), browse(&["*.example.com"]), false);
        let (tx, _rx) = mpsc::unbounded_channel();
        b.channel.attach_link(pairing(1), 1, tx, true, &[]);
        let grant = b.channel.request_session(&pairing(1), "demo").unwrap();
        assert_eq!(grant.level, Level::Browse);
        assert_eq!(rules(&grant.sites), ["*.example.com"]);

        let (tx, mut rx) = mpsc::unbounded_channel();
        b.channel.attach_link(pairing(2), 2, tx, false, &[]);
        b.channel
            .set_projects(Some("other".into()), projects(&["demo", "other"]));
        b.channel.open_session(&pairing(2)).unwrap();
        let open = loop {
            match rx.try_recv() {
                Ok(LinkCommand::Send {
                    body: Body::SessionOpen(open),
                    ..
                }) => break open,
                Ok(_) => {}
                Err(_) => panic!("expected session.open"),
            }
        };
        assert_eq!(
            open.level,
            Level::View,
            "the extension did not announce level.browse"
        );
        assert_eq!(rules(&open.sites), ["*.example.com"]);
    }

    #[test]
    fn a_changed_policy_reaches_every_open_session_once() {
        let tmp = tempfile::tempdir().unwrap();
        let b = browsing(tmp.path(), browse(&["*.example.com"]), false);
        let (mut rx, _) = browse_link(&b.channel, true);
        b.channel.refresh_policies();
        assert!(policies(&mut rx).is_empty(), "nothing changed");
        *b.policy.lock().unwrap() = browse(&["*.example.com", "https://b.test"]);
        b.channel.refresh_policies();
        let sent = policies(&mut rx);
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].level, Level::Browse);
        assert_eq!(rules(&sent[0].sites), ["*.example.com", "https://b.test"]);
        *b.policy.lock().unwrap() = policy(BrowserLevel::View, SitesMode::List, &[]);
        b.channel
            .set_projects(Some("demo".into()), projects(&["demo", "other"]));
        let sent = policies(&mut rx);
        assert_eq!(sent.len(), 1, "set_projects refreshes too");
        assert_eq!(sent[0].level, Level::View);
    }

    #[tokio::test]
    async fn a_tool_call_sends_the_current_policy_before_the_op() {
        let tmp = tempfile::tempdir().unwrap();
        let b = browsing(tmp.path(), browse(&["*.example.com"]), false);
        let (mut rx, _) = browse_link(&b.channel, true);
        *b.policy.lock().unwrap() = browse(&["*.example.com", "https://c.test"]);
        let caller = Arc::clone(&b.channel);
        let call = tokio::spawn(async move {
            caller
                .call(
                    &demo(),
                    "scroll",
                    &json!({"tabRef": "t1", "direction": "down"}),
                )
                .await
        });
        let Some(LinkCommand::Send {
            body: Body::SessionPolicy(sent),
            ..
        }) = rx.recv().await
        else {
            panic!("expected session.policy first");
        };
        assert_eq!(rules(&sent.sites), ["*.example.com", "https://c.test"]);
        let Some(LinkCommand::OpCall { body, reply, .. }) = rx.recv().await else {
            panic!("expected op.call");
        };
        assert_eq!(body.op, Op::Scroll);
        assert_eq!(
            body.direction,
            Some(speedwave_browser_protocol::ScrollDirection::Down)
        );
        reply
            .send(OpResultBody {
                result: Some(OpOutput::Tab(TabOutput {
                    tab: TabRef::new("t1").unwrap(),
                    origin: Origin::new("https://a.example.com").unwrap(),
                })),
                error: None,
            })
            .unwrap();
        let result = call.await.unwrap();
        assert_eq!(
            result["structuredContent"],
            json!({"tabRef": "t1", "origin": "https://a.example.com"})
        );
    }

    #[tokio::test]
    async fn a_view_project_gets_browse_disabled_without_an_op() {
        let tmp = tempfile::tempdir().unwrap();
        let b = browsing(
            tmp.path(),
            policy(BrowserLevel::View, SitesMode::List, &[]),
            false,
        );
        let (mut rx, _) = browse_link(&b.channel, true);
        let result = b
            .channel
            .call(
                &demo(),
                "navigate",
                &json!({"tabRef": "t1", "linkRef": "e3"}),
            )
            .await;
        assert_eq!(text(&result), refusal(ErrorCode::BrowseDisabled));
        assert!(drain(&mut rx).is_empty(), "no op.call");
        assert!(audit(tmp.path(), "demo").contains("\"outcome\":\"BROWSE_DISABLED\""));
    }

    async fn answered(
        b: &Browsing,
        rx: mpsc::UnboundedReceiver<LinkCommand>,
        tool: &str,
        args: Value,
        output: OpOutput,
    ) -> (Value, Vec<OpCallBody>) {
        let answering = answer(rx, vec![output]);
        let result = b.channel.call(&demo(), tool, &args).await;
        (result, answering.await.unwrap())
    }

    fn reached(tab: &str, origin: &str) -> OpOutput {
        OpOutput::Tab(TabOutput {
            tab: TabRef::new(tab).unwrap(),
            origin: Origin::new(origin).unwrap(),
        })
    }

    #[tokio::test]
    async fn a_navigation_moves_the_tab_to_an_allowed_origin() {
        let tmp = tempfile::tempdir().unwrap();
        let b = browsing(tmp.path(), browse(&["*.example.com"]), false);
        let (rx, _) = browse_link(&b.channel, true);
        let (result, sent) = answered(
            &b,
            rx,
            "navigate",
            json!({"tabRef": "t1", "linkRef": "#e12"}),
            reached("t1", "https://docs.example.com"),
        )
        .await;
        assert_eq!(sent[0].op, Op::Navigate);
        assert_eq!(sent[0].link.as_ref().map(|l| l.as_str()), Some("e12"));
        assert_eq!(
            result["structuredContent"]["origin"],
            "https://docs.example.com"
        );
        assert_eq!(sessions(&b.channel)[0].2, 1);
        let journal = audit(tmp.path(), "demo");
        assert!(journal.contains("\"tool\":\"navigate\",\"tab\":\"t1\",\"origin\":\"https://docs.example.com\",\"outcome\":\"ok\""), "{journal}");
    }

    #[tokio::test]
    async fn a_navigation_that_ends_outside_the_allowed_sites_drops_the_tab() {
        let tmp = tempfile::tempdir().unwrap();
        let b = browsing(tmp.path(), browse(&["*.example.com"]), false);
        let (rx, _) = browse_link(&b.channel, true);
        let (result, _) = answered(
            &b,
            rx,
            "navigate",
            json!({"tabRef": "t1", "linkRef": "e1"}),
            reached("t1", "https://evil.test"),
        )
        .await;
        assert_eq!(text(&result), refusal(ErrorCode::OriginNotAllowed));
        assert_eq!(sessions(&b.channel)[0].2, 0, "the tab left the session");
        let journal = audit(tmp.path(), "demo");
        assert_eq!(journal.matches("\"kind\":\"tab.removed\"").count(), 1);
        assert!(journal.contains("\"outcome\":\"ORIGIN_NOT_ALLOWED\""));
    }

    #[tokio::test]
    async fn a_url_the_model_built_never_reaches_the_browser() {
        let tmp = tempfile::tempdir().unwrap();
        let b = browsing(tmp.path(), browse(&["https://a.example.com"]), false);
        let (mut rx, _) = browse_link(&b.channel, true);
        let result = b
            .channel
            .call(
                &demo(),
                "navigate",
                &json!({"tabRef": "t1", "url": "https://a.example.com/search?q=SENTINEL-997"}),
            )
            .await;
        assert_eq!(text(&result), refusal(ErrorCode::UrlNotFromPage));
        assert!(drain(&mut rx).is_empty(), "no op.call");
        assert!(!audit(tmp.path(), "demo").contains("SENTINEL-997"));
    }

    #[tokio::test]
    async fn an_opened_tab_is_the_agent_s_and_close_tab_closes_only_it() {
        let tmp = tempfile::tempdir().unwrap();
        let b = browsing(tmp.path(), browse(&["*.example.com"]), false);
        let (rx, _) = browse_link(&b.channel, true);
        let (opened, sent) = answered(
            &b,
            rx,
            "openTab",
            json!({"tabRef": "t1", "linkRef": "e4"}),
            reached("t2", "https://docs.example.com"),
        )
        .await;
        assert_eq!(sent[0].tab, Some(TabRef::new("t1").unwrap()));
        assert_eq!(opened["structuredContent"]["tabRef"], "t2");
        assert_eq!(sessions(&b.channel)[0].2, 2);

        let mine = b
            .channel
            .call(&demo(), "closeTab", &json!({"tabRef": "t1"}))
            .await;
        assert_eq!(text(&mine), refusal(ErrorCode::TabNotOpenedByAgent));

        let (tx, rx) = mpsc::unbounded_channel();
        b.channel.attach_link(pairing(1), 3, tx, true, &[]);
        let (closed, sent) = answered(
            &b,
            rx,
            "closeTab",
            json!({"tabRef": "t2"}),
            OpOutput::ClosedTab(ClosedTabOutput {
                tab: TabRef::new("t2").unwrap(),
            }),
        )
        .await;
        assert_eq!(sent[0].op, Op::CloseTab);
        assert_eq!(closed["structuredContent"], json!({"tabRef": "t2"}));
        assert_eq!(sessions(&b.channel)[0].2, 1);
    }

    #[tokio::test]
    async fn an_opened_tab_on_a_site_that_is_not_allowed_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let b = browsing(tmp.path(), browse(&["*.example.com"]), false);
        let (rx, _) = browse_link(&b.channel, true);
        let (result, _) = answered(
            &b,
            rx,
            "openTab",
            json!({"tabRef": "t1", "linkRef": "e4"}),
            reached("t2", "https://evil.test"),
        )
        .await;
        assert_eq!(text(&result), refusal(ErrorCode::OriginNotAllowed));
        assert_eq!(sessions(&b.channel)[0].2, 1);
    }

    #[tokio::test]
    async fn a_scroll_that_ends_on_another_origin_drops_the_tab() {
        let tmp = tempfile::tempdir().unwrap();
        let b = browsing(tmp.path(), browse(&["*.example.com"]), false);
        let (rx, _) = browse_link(&b.channel, true);
        let (result, _) = answered(
            &b,
            rx,
            "scroll",
            json!({"tabRef": "t1", "direction": "up"}),
            reached("t1", "https://b.example.com"),
        )
        .await;
        assert_eq!(text(&result), refusal(ErrorCode::TabNotInSession));
        assert_eq!(sessions(&b.channel)[0].2, 0);
    }

    async fn moved_during_the_call(
        tool: &'static str,
        caller: Caller,
        output: OpOutput,
    ) -> (Value, Option<Origin>, String) {
        during_the_call(
            tool,
            caller,
            navigated_to("https://docs.example.com"),
            output,
        )
        .await
    }

    fn navigated_to(origin: &'static str) -> impl FnOnce(&Channel, &SessionId) {
        move |channel, session| {
            channel.event(
                &pairing(1),
                Some(session),
                event(EventKind::NavNavigated, "t1", Some(origin)),
            );
        }
    }

    fn closed_by_desktop(channel: &Channel, _: &SessionId) {
        assert!(channel.end_session(&pairing(1)));
    }

    async fn during_the_call(
        tool: &'static str,
        caller: Caller,
        meanwhile: impl FnOnce(&Channel, &SessionId),
        output: OpOutput,
    ) -> (Value, Option<Origin>, String) {
        let tmp = tempfile::tempdir().unwrap();
        let b = browsing(tmp.path(), browse(&["*.example.com"]), false);
        let (mut rx, session) = browse_link(&b.channel, true);
        let calling = Arc::clone(&b.channel);
        let call =
            tokio::spawn(
                async move { calling.call(&caller, tool, &json!({"tabRef": "t1"})).await },
            );
        let Some(LinkCommand::OpCall { reply, .. }) = rx.recv().await else {
            panic!("expected op.call");
        };
        meanwhile(&b.channel, &session);
        reply
            .send(OpResultBody {
                result: Some(output),
                error: None,
            })
            .unwrap();
        let result = call.await.unwrap();
        let held = b
            .channel
            .lock()
            .sessions
            .values()
            .find_map(|open| open.session.tab(&TabRef::new("t1").unwrap()))
            .map(|tab| tab.origin.clone());
        (result, held, audit(tmp.path(), "demo"))
    }

    #[tokio::test]
    async fn a_page_read_on_the_origin_the_tab_moved_to_during_the_call_keeps_the_tab() {
        let (result, held, journal) = moved_during_the_call(
            "readPage",
            demo(),
            OpOutput::ReadPage(ReadPageOutput {
                tab: TabRef::new("t1").unwrap(),
                origin: Origin::new("https://docs.example.com").unwrap(),
                text: "docs".into(),
                cursor: None,
                skipped_frames: Vec::new(),
                frame_origins: Vec::new(),
            }),
        )
        .await;
        assert!(result.get("isError").is_none(), "{result}");
        assert_eq!(held, Some(Origin::new("https://docs.example.com").unwrap()));
        assert!(journal.contains("\"tool\":\"read_page\",\"tab\":\"t1\",\"origin\":\"https://docs.example.com\",\"outcome\":\"ok\""), "{journal}");
    }

    #[tokio::test]
    async fn a_screenshot_on_the_origin_the_tab_moved_to_during_the_call_keeps_the_tab() {
        let (result, held, journal) = moved_during_the_call(
            "screenshot",
            caller("demo", ScreenshotAccess::Enabled),
            OpOutput::Screenshot(ScreenshotOutput {
                tab: TabRef::new("t1").unwrap(),
                origin: Origin::new("https://docs.example.com").unwrap(),
                image: JpegImage::new("_9j_2w").unwrap(),
                width: 4,
                height: 2,
                masked: 0,
            }),
        )
        .await;
        assert!(result.get("isError").is_none(), "{result}");
        assert_eq!(held, Some(Origin::new("https://docs.example.com").unwrap()));
        assert!(journal.contains("\"tool\":\"screenshot\",\"tab\":\"t1\",\"origin\":\"https://docs.example.com\",\"outcome\":\"ok\""), "{journal}");
    }

    fn page_on(origin: &str) -> OpOutput {
        OpOutput::ReadPage(ReadPageOutput {
            tab: TabRef::new("t1").unwrap(),
            origin: Origin::new(origin).unwrap(),
            text: "page".into(),
            cursor: None,
            skipped_frames: Vec::new(),
            frame_origins: Vec::new(),
        })
    }

    #[tokio::test]
    async fn a_page_read_that_arrives_after_the_session_closed_answers_no_session() {
        let (result, held, journal) = during_the_call(
            "readPage",
            demo(),
            closed_by_desktop,
            page_on("https://a.example.com"),
        )
        .await;
        assert_eq!(text(&result), refusal(ErrorCode::NoSession));
        assert_eq!(held, None);
        assert!(journal.contains("\"tool\":\"read_page\",\"tab\":\"t1\",\"origin\":\"https://a.example.com\",\"outcome\":\"NO_SESSION\""), "{journal}");
    }

    #[tokio::test]
    async fn a_screenshot_that_arrives_after_the_session_closed_answers_no_session() {
        let (result, held, journal) = during_the_call(
            "screenshot",
            caller("demo", ScreenshotAccess::Enabled),
            closed_by_desktop,
            OpOutput::Screenshot(ScreenshotOutput {
                tab: TabRef::new("t1").unwrap(),
                origin: Origin::new("https://a.example.com").unwrap(),
                image: JpegImage::new("_9j_2w").unwrap(),
                width: 4,
                height: 2,
                masked: 0,
            }),
        )
        .await;
        assert_eq!(text(&result), refusal(ErrorCode::NoSession));
        assert_eq!(held, None);
        assert!(journal.contains("\"tool\":\"screenshot\",\"tab\":\"t1\",\"origin\":\"https://a.example.com\",\"outcome\":\"NO_SESSION\""), "{journal}");
    }

    #[tokio::test]
    async fn a_page_read_after_the_tab_moved_off_the_allowed_sites_during_the_call_is_refused() {
        let (result, held, journal) = during_the_call(
            "readPage",
            demo(),
            navigated_to("https://evil.test"),
            page_on("https://evil.test"),
        )
        .await;
        assert_eq!(text(&result), refusal(ErrorCode::TabNotInSession));
        assert_eq!(held, None, "the navigation dropped the tab");
        assert_eq!(journal.matches("\"kind\":\"tab.removed\"").count(), 1);
        assert!(journal.contains("\"tool\":\"read_page\",\"tab\":\"t1\",\"origin\":\"https://a.example.com\",\"outcome\":\"TAB_NOT_IN_SESSION\""), "{journal}");
        assert!(
            !journal.contains("\"origin\":\"https://evil.test\",\"outcome\""),
            "{journal}"
        );
    }

    #[test]
    fn a_browse_session_keeps_a_tab_the_person_moves_to_an_allowed_site() {
        let tmp = tempfile::tempdir().unwrap();
        let b = browsing(tmp.path(), browse(&["*.example.com"]), false);
        let (_rx, session) = browse_link(&b.channel, true);
        let on = |body: EventBody| b.channel.event(&pairing(1), Some(&session), body);
        on(event(
            EventKind::NavNavigated,
            "t1",
            Some("https://docs.example.com"),
        ));
        assert_eq!(sessions(&b.channel)[0].2, 1);
        on(event(
            EventKind::NavNavigated,
            "t1",
            Some("https://evil.test"),
        ));
        assert_eq!(sessions(&b.channel)[0].2, 0);
    }

    #[test]
    fn a_site_approval_is_journaled_stored_in_ask_mode_and_sent_back() {
        let tmp = tempfile::tempdir().unwrap();
        let b = browsing(
            tmp.path(),
            policy(BrowserLevel::Browse, SitesMode::Ask, &[]),
            true,
        );
        let (mut rx, session) = browse_link(&b.channel, true);
        *b.policy.lock().unwrap() =
            policy(BrowserLevel::Browse, SitesMode::Ask, &["https://new.test"]);
        b.channel.event(
            &pairing(1),
            Some(&session),
            EventBody {
                kind: EventKind::SiteApproved,
                tab: None,
                origin: Some(Origin::new("https://new.test").unwrap()),
                title: None,
                blocker: None,
            },
        );
        assert_eq!(
            *b.approvals.lock().unwrap(),
            [("demo".to_string(), "https://new.test".to_string())]
        );
        let sent = policies(&mut rx);
        assert_eq!(sent.len(), 1);
        assert_eq!(rules(&sent[0].sites), ["https://new.test"]);
        assert!(audit(tmp.path(), "demo")
            .contains("\"kind\":\"site.approved\",\"origin\":\"https://new.test\""));
    }

    #[test]
    fn a_refused_approval_still_sends_the_policy_so_the_extension_withdraws_it() {
        let tmp = tempfile::tempdir().unwrap();
        let b = browsing(tmp.path(), browse(&["https://a.example.com"]), false);
        let (mut rx, session) = browse_link(&b.channel, true);
        let approval = |origin: &str| EventBody {
            kind: EventKind::SiteApproved,
            tab: None,
            origin: Some(Origin::new(origin).unwrap()),
            title: None,
            blocker: None,
        };
        b.channel
            .event(&pairing(1), Some(&session), approval("https://new.test"));
        let sent = policies(&mut rx);
        assert_eq!(sent.len(), 1, "sent although nothing changed");
        assert_eq!(rules(&sent[0].sites), ["https://a.example.com"]);
        b.channel
            .event(&pairing(1), None, approval("https://other.test"));
        assert_eq!(b.approvals.lock().unwrap().len(), 1, "outside the session");
        assert_eq!(
            audit(tmp.path(), "demo")
                .matches("\"kind\":\"site.approved\"")
                .count(),
            1
        );
    }

    #[test]
    fn a_blocked_download_is_journaled_without_its_address() {
        let tmp = tempfile::tempdir().unwrap();
        let b = browsing(tmp.path(), browse(&["*.example.com"]), false);
        let (_rx, session) = browse_link(&b.channel, true);
        b.channel.event(
            &pairing(1),
            Some(&session),
            event(EventKind::DownloadBlocked, "t1", None),
        );
        assert!(audit(tmp.path(), "demo").contains("\"kind\":\"download.blocked\",\"tab\":\"t1\""));
    }
}

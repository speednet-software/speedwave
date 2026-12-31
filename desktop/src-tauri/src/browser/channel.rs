use std::collections::{BTreeSet, HashMap};
use std::mem;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::Value;
use speedwave_browser_journal::{
    ActionName, ActionRecord, DecisionSource, Event, Outcome, RevokedBy,
};
use speedwave_browser_policy::{
    act_output, action_pending, action_unconfirmed, closed_tab_output, decide, error_result,
    failure, field_step_denial, list_tabs_output, read_page_output, refusal_in, screenshot_result,
    success_result, tab_output, upload_action, user_step_denial, Access, ActCall, ActionCheck,
    ActionVerdict, Announced, Arrival, BrowserLevel, CallTime, ContentNonce, Decision, Denial,
    Navigation, PlannedAction, ProjectConsents, ProjectFile, ProjectPolicy, Reach,
    ScreenshotAccess, Session, Settlement, SiteWait, Tool, UploadRefusal,
};
use speedwave_browser_protocol::{
    desktop_pairing, instance_id, ActionEffect, Body, ConsentAnswerBody, ConsentId,
    ConsentMode as WireConsent, ConsentRequestBody, EcdhKeyPair, EmptyBody, ErrorCode, EventBody,
    EventKind, InstanceId, Level, Op, OpCallBody, OpCancelBody, OpCommitBody, OpOutput,
    OpPrepareBody, OpPreparedBody, OpResultBody, Origin, PairRevokeBody, PairingId, PrepareId,
    PreparedReport, ProjectActiveBody, SessionCloseBody, SessionCloseReason, SessionId,
    SessionOpenBody, SessionPagesBody, SessionPolicyBody, SiteRequestBody, SitesPolicy, TabRef,
    UserStep, INSTANCE_PURPOSE, MAX_PREPARE_TTL_MS,
};
use tokio::sync::{mpsc, oneshot, Notify, OwnedSemaphorePermit, Semaphore};
use zeroize::Zeroizing;

use super::journal::Journal;
use super::pairing::{ConfirmError, PairingRecord, PairingStore, PairingWindows, StartError};
use super::random_bytes;
use super::upload::{self, StagedUpload};

const MAX_CONNECTIONS: usize = 8;
pub(super) const OP_TIMEOUT: Duration = Duration::from_secs(30);
const MIN_COMMIT_WAIT: Duration = Duration::from_secs(5);
const ANNOUNCED_NOTHING: Announced = Announced {
    level: Level::View,
    screenshots: false,
};

pub(super) type InstallSecret =
    Arc<dyn Fn(&str, &[u8]) -> Result<Zeroizing<[u8; 32]>, String> + Send + Sync>;

pub(super) type NerGate = Arc<dyn Fn(&str) -> bool + Send + Sync>;

pub(super) type PolicyOf = Arc<dyn Fn(&str) -> ProjectPolicy + Send + Sync>;

pub(super) type ApproveSite = Arc<dyn Fn(&str, &Origin) -> bool + Send + Sync>;

pub(super) type ConsentWaiting = Arc<dyn Fn(&str) + Send + Sync>;

pub(super) type ScreenshotsRequested = Arc<dyn Fn(&str, &Origin) + Send + Sync>;

pub(super) type StageUpload = Arc<
    dyn Fn(&str, &[ProjectFile]) -> Result<Vec<StagedUpload>, (UploadRefusal, String)>
        + Send
        + Sync,
>;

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
    Prepare {
        body: OpPrepareBody,
        session: SessionId,
        reply: oneshot::Sender<OpPreparedBody>,
    },
    Commit {
        body: OpCommitBody,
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
    announced: Announced,
}

struct OpenSession {
    session: Session,
    policy: ProjectPolicy,
    level: Level,
    stopped: bool,
    consents: ProjectConsents,
    pages: Option<SessionPagesBody>,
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
    pub(crate) acts: bool,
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
    pub(super) consent: WireConsent,
    pub(super) pages: Option<SessionPagesBody>,
    pub(super) replaced: Option<SessionId>,
}

struct CallDone {
    result: Value,
    tab: Option<TabRef>,
    origin: Option<Origin>,
}

type CallFailure = (Denial, Option<TabRef>, Option<Origin>);

enum AttemptFailure {
    Final(CallFailure),
    AwaitsSite(CallFailure),
}

enum SiteWaitEnd {
    Answered,
    DeadlinePassed,
    Refused(ErrorCode),
}

enum Step {
    Commit(Option<DecisionSource>, Option<ConsentId>),
    Wait(ConsentId),
    AskSite,
}

pub(super) struct Hooks {
    pub(super) ner_gate: NerGate,
    pub(super) policy_of: PolicyOf,
    pub(super) approve_site: ApproveSite,
    pub(super) consent_waiting: ConsentWaiting,
    pub(super) screenshots_requested: ScreenshotsRequested,
    pub(super) stage_upload: StageUpload,
    pub(super) call_time: CallTime,
}

pub(super) struct Channel {
    secret: InstallSecret,
    ner_gate: NerGate,
    policy_of: PolicyOf,
    approve_site: ApproveSite,
    consent_waiting: ConsentWaiting,
    screenshots_requested: ScreenshotsRequested,
    stage_upload: StageUpload,
    call_time: CallTime,
    uploads: PathBuf,
    answers: Notify,
    journal: Journal,
    store: PairingStore,
    state: Mutex<State>,
    connections: Arc<Semaphore>,
    next_conn: AtomicU64,
}

impl From<CallFailure> for AttemptFailure {
    fn from(failed: CallFailure) -> Self {
        AttemptFailure::Final(failed)
    }
}

impl Channel {
    pub(super) fn new(browser_dir: PathBuf, secret: InstallSecret, hooks: Hooks) -> Arc<Self> {
        Arc::new(Self {
            secret,
            ner_gate: hooks.ner_gate,
            policy_of: hooks.policy_of,
            approve_site: hooks.approve_site,
            consent_waiting: hooks.consent_waiting,
            screenshots_requested: hooks.screenshots_requested,
            stage_upload: hooks.stage_upload,
            call_time: hooks.call_time,
            uploads: upload::uploads_root(&browser_dir),
            answers: Notify::new(),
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
        desktop_pairing(id, |purpose, context| (self.secret)(purpose, context))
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
        let mut settled = false;
        {
            let mut state = self.lock();
            let State {
                sessions, links, ..
            } = &mut *state;
            for (pairing, open) in sessions
                .iter_mut()
                .filter(|(_, open)| open.session.project() == project)
            {
                let link = links.get(pairing);
                let announced = link.map_or(ANNOUNCED_NOTHING, |l| l.announced);
                let (level, sites) = policy.wire(announced.level);
                let consent = policy.wire_consent();
                let changed = level != open.level
                    || sites != open.policy.wire(Level::View).1
                    || consent != open.policy.wire_consent();
                open.policy = policy.clone();
                open.level = level;
                let dropped = if level == Level::Act {
                    Vec::new()
                } else {
                    open.consents.follow_level(BrowserLevel::View)
                };
                settled |= !dropped.is_empty();
                let Some(link) = link else {
                    continue;
                };
                let session = open.session.id().clone();
                if changed || always {
                    let _ = link.tx.send(LinkCommand::Send {
                        body: Body::SessionPolicy(SessionPolicyBody {
                            level,
                            sites,
                            consent,
                        }),
                        session: Some(session.clone()),
                    });
                }
                send_cancels(link, &session, dropped);
                if announced.acts() {
                    let pages = policy.session_pages(announced.screenshots);
                    if always || open.pages.as_ref() != Some(&pages) {
                        let _ = link.tx.send(LinkCommand::Send {
                            body: Body::SessionPages(pages.clone()),
                            session: Some(session),
                        });
                        open.pages = Some(pages);
                    }
                }
            }
        }
        if settled {
            self.answers.notify_waiters();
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
        announced: Announced,
        lost_sessions: &[SessionId],
    ) {
        let closed = {
            let mut state = self.lock();
            let link = Link {
                conn,
                tx,
                announced,
            };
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
            let announced = state
                .links
                .get(pairing)
                .map_or(ANNOUNCED_NOTHING, |l| l.announced);
            let (id, open) = new_session(&project, (self.policy_of)(&project), announced)?;
            let level = open.level;
            let sites = open.policy.wire(announced.level).1;
            let consent = open.policy.wire_consent();
            let pages = open.pages.clone();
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
                consent,
                pages,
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
            let announced = state
                .links
                .get(pairing)
                .map_or(ANNOUNCED_NOTHING, |l| l.announced);
            let (id, open) = new_session(&project, (self.policy_of)(&project), announced)?;
            let body = Body::SessionOpen(SessionOpenBody {
                project_label: project.clone(),
                level: open.level,
                sites: open.policy.wire(announced.level).1,
                consent: open.policy.wire_consent(),
            });
            let pages = open.pages.clone();
            state.sessions.insert(*pairing, open);
            if let Some(link) = state.links.get(pairing) {
                let _ = link.tx.send(LinkCommand::Send {
                    body,
                    session: Some(id.clone()),
                });
                if let Some(pages) = pages {
                    let _ = link.tx.send(LinkCommand::Send {
                        body: Body::SessionPages(pages),
                        session: Some(id.clone()),
                    });
                }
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
        let (project, record, requested) = {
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
            let requested = match (event.kind, &event.origin) {
                (EventKind::ScreenshotsRequest, Some(origin)) => Some(origin.clone()),
                _ => None,
            };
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
                (EventKind::TabRemoved | EventKind::DebuggerDetached, Some(tab), _) => {
                    open.consents.invalidate_tab(&tab);
                    open.session
                        .remove_tab(&tab)
                        .then_some(Event::TabRemoved { tab })
                }
                (EventKind::NavNavigated, Some(tab), Some(origin)) => {
                    let navigation = open
                        .session
                        .navigate(&tab, origin, open.level, &open.policy);
                    (navigation == Navigation::Dropped).then_some(Event::TabRemoved { tab })
                }
                (EventKind::SiteDenied, None, Some(origin)) => {
                    open.session.deny_site(origin);
                    None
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
                (EventKind::Stop, ..) => {
                    open.consents.stop();
                    (!mem::replace(&mut open.stopped, true)).then(|| Event::SessionStopped {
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
            (project, recorded, requested)
        };
        self.answers.notify_waiters();
        if let Some(origin) = requested {
            (self.screenshots_requested)(&project, &origin);
        }
        if let Some(event) = record {
            self.journal_project(&project, event);
        }
    }

    pub(super) fn stop_session(&self, pairing: &PairingId) -> Result<(), ErrorCode> {
        let record = {
            let mut state = self.lock();
            let State {
                sessions, links, ..
            } = &mut *state;
            let open = sessions.get_mut(pairing).ok_or(ErrorCode::NoSession)?;
            let link = links.get(pairing).ok_or(ErrorCode::BrowserNotConnected)?;
            if !link.announced.acts() {
                return Err(ErrorCode::UpdateExtension);
            }
            let session = open.session.id().clone();
            let dropped = open.consents.stop();
            send_cancels(link, &session, dropped);
            let _ = link.tx.send(LinkCommand::Send {
                body: Body::SessionStop(EmptyBody {}),
                session: Some(session.clone()),
            });
            (!mem::replace(&mut open.stopped, true))
                .then(|| (open.session.project().to_string(), session))
        };
        self.answers.notify_waiters();
        if let Some((project, session)) = record {
            self.journal_project(&project, Event::SessionStopped { session });
        }
        Ok(())
    }

    pub(super) fn consent_answer(
        &self,
        pairing: &PairingId,
        session: Option<&SessionId>,
        answer: ConsentAnswerBody,
    ) {
        let answered = self
            .lock()
            .sessions
            .get_mut(pairing)
            .filter(|open| Some(open.session.id()) == session)
            .map(|open| {
                open.consents.answer(
                    &answer.consent_id,
                    &answer.action_digest,
                    answer.answer,
                    Instant::now(),
                )
            });
        match answered {
            Some(Ok(_)) => self.answers.notify_waiters(),
            Some(Err(refused)) => log::debug!("browser consent answer refused: {refused:?}"),
            None => log::debug!("browser consent answer outside the open session"),
        }
    }

    pub(super) fn sweep_consents(&self) {
        let now = Instant::now();
        let mut settled = false;
        {
            let mut state = self.lock();
            let State {
                sessions, links, ..
            } = &mut *state;
            for (pairing, open) in sessions.iter_mut() {
                let dropped = open.consents.expire(now);
                settled |= !dropped.is_empty();
                if let Some(link) = links.get(pairing) {
                    send_cancels(link, open.session.id(), dropped);
                }
            }
        }
        if settled {
            self.answers.notify_waiters();
        }
    }

    pub(super) fn act_available(&self) -> bool {
        self.lock().links.values().any(|link| link.announced.acts())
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
        if let Some(open) = self
            .lock()
            .sessions
            .get_mut(pairing)
            .filter(|open| Some(open.session.id()) == session)
        {
            open.session.answer_site();
        }
        self.answers.notify_waiters();
    }

    pub(super) async fn call(&self, caller: &Caller, tool: &str, args: &Value) -> Value {
        let (result, line) = self.logged_call(caller, tool, args).await;
        log::info!("{line}");
        result
    }

    async fn logged_call(&self, caller: &Caller, tool: &str, args: &Value) -> (Value, String) {
        let started = Instant::now();
        let line = |tab: Option<&TabRef>, code: Option<ErrorCode>| {
            call_line(tool, tab, code, started.elapsed())
        };
        let project = caller.project.as_str();
        if self.journal.ready(project).is_err() {
            return (
                error_result(&failure(ErrorCode::AuditUnavailable)),
                line(None, Some(ErrorCode::AuditUnavailable)),
            );
        }
        let (outcome, tab, origin, result) =
            match self.call_inner(caller, tool, args, started).await {
                Ok(done) => (Outcome::Ok, done.tab, done.origin, done.result),
                Err((denial, tab, origin)) => (
                    Outcome::Error(denial.code),
                    tab,
                    origin,
                    error_result(&denial),
                ),
            };
        let code = match outcome {
            Outcome::Ok => None,
            Outcome::Error(code) => Some(code),
        };
        let logged_tab = tab.clone();
        let recorded = self.journal.project(
            project,
            Event::ToolCall {
                tool: Tool::from_name(tool).and_then(Tool::op),
                tab,
                origin,
                outcome,
            },
        );
        match recorded {
            Ok(()) => (result, line(logged_tab.as_ref(), code)),
            Err(_) => (
                error_result(&failure(ErrorCode::AuditUnavailable)),
                line(logged_tab.as_ref(), Some(ErrorCode::AuditUnavailable)),
            ),
        }
    }

    async fn call_inner(
        &self,
        caller: &Caller,
        tool: &str,
        args: &Value,
        started: Instant,
    ) -> Result<CallDone, CallFailure> {
        let project = caller.project.as_str();
        let call = format!("{tool} {args}");
        loop {
            let seen = self.site_answers(project);
            let pending = match self.attempt(caller, tool, args, started).await {
                Ok(done) => {
                    self.end_site_wait(project, &call);
                    return Ok(done);
                }
                Err(AttemptFailure::Final((denial, tab, origin))) => {
                    self.end_site_wait(project, &call);
                    return Err((self.explained(project, denial), tab, origin));
                }
                Err(AttemptFailure::AwaitsSite(pending)) => pending,
            };
            let deadline = self.call_time.answer_deadline(started);
            match self.wait_for_site(project, &call, seen, deadline).await {
                SiteWaitEnd::Answered => {}
                SiteWaitEnd::DeadlinePassed => return Err(pending),
                SiteWaitEnd::Refused(code) => {
                    self.end_site_wait(project, &call);
                    return Err((failure(code), pending.1, pending.2));
                }
            }
        }
    }

    async fn attempt(
        &self,
        caller: &Caller,
        tool: &str,
        args: &Value,
        started: Instant,
    ) -> Result<CallDone, AttemptFailure> {
        let project = caller.project.as_str();
        let active = self.lock().active.as_deref() == Some(project);
        if !active && (self.ner_gate)(project) {
            return Err((failure(ErrorCode::ProjectNotActive), None, None).into());
        }
        let policy = self.refresh(project, false);
        let routed = {
            let mut state = self.lock();
            let held = state.project_pairing(project);
            if let Some(open) = state.project_session_mut(project) {
                open.session.expire_addresses(Instant::now());
            }
            let link = held.and_then(|pairing| state.links.get(&pairing));
            let act_capable = link.is_some_and(|link| link.announced.acts());
            let screenshots_capable = link.is_some_and(|link| link.announced.screenshots);
            let reach = match held.and_then(|pairing| state.sessions.get(&pairing)) {
                Some(open) if link.is_some() => Reach::Session(&open.session),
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
                act_capable,
                screenshots_capable,
            };
            let decision = decide(tool, args, reach, access);
            let open = held.and_then(|pairing| state.sessions.get_mut(&pairing));
            if let (Decision::Allow(body), Some(open)) = (&decision, open) {
                if let Some(tab) = &body.tab {
                    if !open.consents.follow_op(body.op, tab).is_empty() {
                        self.answers.notify_waiters();
                    }
                }
                if let Some(url) = &body.url {
                    open.session.send_address(url, &policy, Instant::now());
                }
            }
            match decision {
                Decision::Deny(denial) => return Err((denial, None, None).into()),
                Decision::Act(call) => Err(call),
                Decision::Allow(body) => {
                    let Some((link, open)) = held.and_then(|pairing| {
                        Some((state.links.get(&pairing)?, state.sessions.get(&pairing)?))
                    }) else {
                        return Err((failure(ErrorCode::NoSession), None, None).into());
                    };
                    let origin = body
                        .tab
                        .as_ref()
                        .and_then(|t| open.session.tab(t))
                        .map(|t| t.origin.clone());
                    if open.stopped {
                        return Err((failure(ErrorCode::StoppedByUser), body.tab, origin).into());
                    }
                    Ok((link.tx.clone(), open.session.id().clone(), body, origin))
                }
            }
        };
        let (tx, session_id, body, origin) = match routed {
            Ok(routed) => routed,
            Err(call) => return self.act(caller, call, started).await,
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
            return Err(failed(ErrorCode::BrowserNotConnected).into());
        }
        let op_wait = OP_TIMEOUT.min(
            self.call_time
                .deadline(started)
                .saturating_duration_since(Instant::now()),
        );
        let body = match tokio::time::timeout(op_wait, answer).await {
            Err(_) => return Err(failed(ErrorCode::Timeout).into()),
            Ok(Err(_)) => return Err(failed(ErrorCode::BrowserNotConnected).into()),
            Ok(Ok(body)) => body,
        };
        let result = match (body.error, body.result) {
            (Some(ErrorCode::ConsentPending), _) => {
                return Err(AttemptFailure::AwaitsSite(failed(
                    ErrorCode::ConsentPending,
                )))
            }
            (Some(code), _) => return Err(failed(code).into()),
            (None, Some(OpOutput::ListTabs(list))) if op == Op::ListTabs => {
                let mut state = self.lock();
                let Some(open) = state.project_session_mut(project) else {
                    return Err(failed(ErrorCode::NoSession).into());
                };
                open.session.read_titles(&list.tabs);
                success_result(list_tabs_output(
                    &list.tabs,
                    &open.session,
                    &content_nonce().map_err(failed)?,
                ))
            }
            (None, Some(OpOutput::ReadPage(page)))
                if op == Op::ReadPage && Some(&page.tab) == tab.as_ref() =>
            {
                self.arrive(project, op, &page.tab, &page.origin)
                    .map_err(failed)?;
                self.read_frames(project, &page.frame_origins);
                let nonce = content_nonce().map_err(failed)?;
                return Ok(CallDone {
                    result: success_result(read_page_output(&page, &nonce)),
                    tab: Some(page.tab),
                    origin: Some(page.origin),
                });
            }
            (None, Some(OpOutput::Screenshot(shot)))
                if op == Op::Screenshot && Some(&shot.tab) == tab.as_ref() =>
            {
                self.arrive(project, op, &shot.tab, &shot.origin)
                    .map_err(failed)?;
                self.read_frames(project, &shot.frame_origins);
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
            _ => return Err(failed(ErrorCode::Internal).into()),
        };
        Ok(CallDone {
            result,
            tab,
            origin,
        })
    }

    async fn act(
        &self,
        caller: &Caller,
        call: ActCall,
        started: Instant,
    ) -> Result<CallDone, AttemptFailure> {
        let project = caller.project.as_str();
        let answer_deadline = self.call_time.answer_deadline(started);
        let tab = call.tab.clone();
        let refused = |denial: Denial, origin: Option<Origin>| (denial, Some(tab.clone()), origin);
        let named_file = match &call.action {
            PlannedAction::Upload { files, .. } => files.first().map_or("", ProjectFile::as_str),
            PlannedAction::Ready(_) => "",
        };
        let (prepare, staged) = self
            .planned(project, &call, named_file)
            .map_err(|denial| refused(denial, None))?;
        let (tx, session) = self
            .act_link(project)
            .map_err(|code| refused(failure(code), None))?;
        let report = self
            .prepared(project, &tx, &session, &prepare, answer_deadline)
            .await
            .map_err(|denial| match denial.code {
                ErrorCode::ConsentPending => AttemptFailure::AwaitsSite(refused(denial, None)),
                _ => refused(denial, None).into(),
            })?;
        let origin = Some(report.top_origin.clone());
        let outcome = self
            .decision(caller, &session, &prepare, &report, answer_deadline)
            .await
            .map_err(|denial| refused(denial, origin.clone()))?;
        let Some((source, consent)) = outcome else {
            return Err(AttemptFailure::AwaitsSite(refused(
                action_pending(),
                origin,
            )));
        };
        let record = decided(&prepare, &report, consent, source);
        let nonce = self
            .stage_uploads_and_journal(project, &session, &prepare, record, &staged, named_file)
            .map_err(|denial| refused(denial, origin.clone()))?;
        let output = self
            .commit(
                &tx,
                session,
                &prepare,
                &report,
                self.call_time.deadline(started),
            )
            .await
            .map_err(|denial| refused(denial, origin.clone()))?;
        let value = act_output(&call, &prepare.action, &output, &nonce)
            .ok_or_else(|| refused(failure(ErrorCode::Internal), origin.clone()))?;
        self.follow_output(project, &output)
            .map_err(|(code, reached)| refused(failure(code), Some(reached)))?;
        let origin = match &output {
            OpOutput::Action(out) => Some(out.origin.clone()),
            OpOutput::Tab(out) => Some(out.origin.clone()),
            _ => origin,
        };
        Ok(CallDone {
            result: success_result(value),
            tab: Some(tab),
            origin,
        })
    }

    fn site_answers(&self, project: &str) -> u64 {
        self.lock()
            .project_session(project)
            .map_or(0, |open| open.session.site_answers())
    }

    fn end_site_wait(&self, project: &str, call: &str) {
        if let Some(open) = self.lock().project_session_mut(project) {
            open.session.end_site_wait(call);
        }
    }

    fn explained(&self, project: &str, denial: Denial) -> Denial {
        if denial.code != ErrorCode::OriginNotAllowed {
            return denial;
        }
        match self.lock().project_session(project) {
            Some(open) => refusal_in(denial.code, &open.policy),
            None => denial,
        }
    }

    async fn wait_for_site(
        &self,
        project: &str,
        call: &str,
        seen: u64,
        deadline: Instant,
    ) -> SiteWaitEnd {
        let asked = {
            let mut state = self.lock();
            let Some(open) = state.project_session_mut(project) else {
                return SiteWaitEnd::Refused(ErrorCode::NoSession);
            };
            if open.session.site_answers() != seen {
                return SiteWaitEnd::Answered;
            }
            match open.session.wait_for_site(call, Instant::now()) {
                SiteWait::Asked => true,
                SiteWait::Waiting => false,
                SiteWait::Expired => return SiteWaitEnd::Refused(ErrorCode::ConsentExpired),
            }
        };
        if asked {
            (self.consent_waiting)(project);
        }
        loop {
            let notified = self.answers.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            {
                let state = self.lock();
                let Some(open) = state.project_session(project) else {
                    return SiteWaitEnd::Refused(ErrorCode::NoSession);
                };
                if open.stopped {
                    return SiteWaitEnd::Refused(ErrorCode::StoppedByUser);
                }
                if open.session.site_answers() != seen {
                    return SiteWaitEnd::Answered;
                }
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() || tokio::time::timeout(left, notified).await.is_err() {
                return SiteWaitEnd::DeadlinePassed;
            }
        }
    }

    fn planned(
        &self,
        project: &str,
        call: &ActCall,
        named_file: &str,
    ) -> Result<(OpPrepareBody, Vec<StagedUpload>), Denial> {
        let mut staged = Vec::new();
        let action = match &call.action {
            PlannedAction::Ready(action) => action.clone(),
            PlannedAction::Upload { element, files } => {
                staged = (self.stage_upload)(project, files)
                    .map_err(|(refusal, received)| refusal.denial(&received))?;
                let planned = staged.iter().map(|s| s.file.clone()).collect();
                upload_action(element.clone(), planned)
                    .map_err(|refusal| refusal.denial(named_file))?
            }
        };
        let prepare_id = PrepareId::new(new_id('p')).map_err(|_| failure(ErrorCode::Internal))?;
        let prepare = OpPrepareBody {
            prepare_id,
            tab: call.tab.clone(),
            action,
            ttl_ms: MAX_PREPARE_TTL_MS,
        };
        Ok((prepare, staged))
    }

    async fn prepared(
        &self,
        project: &str,
        tx: &mpsc::UnboundedSender<LinkCommand>,
        session: &SessionId,
        prepare: &OpPrepareBody,
        answer_deadline: Instant,
    ) -> Result<PreparedReport, Denial> {
        let (reply, answer) = oneshot::channel();
        let sent = tx.send(LinkCommand::Prepare {
            body: prepare.clone(),
            session: session.clone(),
            reply,
        });
        if sent.is_err() {
            return Err(failure(ErrorCode::BrowserNotConnected));
        }
        let prepare_wait =
            OP_TIMEOUT.min(answer_deadline.saturating_duration_since(Instant::now()));
        let prepared = match tokio::time::timeout(prepare_wait, answer).await {
            Err(_) => {
                self.cancel_prepared(project, session, &prepare.prepare_id);
                return Err(failure(ErrorCode::Timeout));
            }
            Ok(Err(_)) => return Err(failure(ErrorCode::BrowserNotConnected)),
            Ok(Ok(prepared)) => prepared,
        };
        if prepared.prepare_id != prepare.prepare_id {
            self.cancel_prepared(project, session, &prepare.prepare_id);
            return Err(failure(ErrorCode::Internal));
        }
        match (prepared.report, prepared.error) {
            (_, Some(code)) => Err(failure(code)),
            (Some(report), None) => Ok(report),
            (None, None) => Err(failure(ErrorCode::Internal)),
        }
    }

    async fn decision(
        &self,
        caller: &Caller,
        session: &SessionId,
        prepare: &OpPrepareBody,
        report: &PreparedReport,
        answer_deadline: Instant,
    ) -> Result<Option<(Option<DecisionSource>, Option<ConsentId>)>, Denial> {
        let project = caller.project.as_str();
        loop {
            match self.decide_action(caller, prepare, report, session)? {
                Step::Commit(source, consent) => return Ok(Some((source, consent))),
                Step::AskSite => return Ok(None),
                Step::Wait(consent) => {
                    let answered = self
                        .await_answer(project, session, &consent, answer_deadline)
                        .await;
                    if let Err(denial) = answered {
                        if denial.code == ErrorCode::UserDenied {
                            self.drop_action(project, session, prepare);
                            self.journal_project(
                                project,
                                decided(
                                    prepare,
                                    report,
                                    Some(consent),
                                    Some(DecisionSource::Denied),
                                ),
                            );
                        }
                        return Err(denial);
                    }
                }
            }
        }
    }

    fn stage_uploads_and_journal(
        &self,
        project: &str,
        session: &SessionId,
        prepare: &OpPrepareBody,
        record: Event,
        staged: &[StagedUpload],
        named_file: &str,
    ) -> Result<ContentNonce, Denial> {
        let ready = self
            .still_acting(project, session)
            .map_err(failure)
            .and_then(|()| content_nonce().map_err(failure))
            .and_then(|nonce| {
                upload::write_staged(staged)
                    .map(|()| nonce)
                    .map_err(|refusal| refusal.denial(named_file))
            })
            .and_then(|nonce| {
                self.journal
                    .project(project, record)
                    .map(|_| nonce)
                    .map_err(|_| failure(ErrorCode::AuditUnavailable))
            });
        if ready.is_err() {
            self.drop_action(project, session, prepare);
        }
        ready
    }

    async fn commit(
        &self,
        tx: &mpsc::UnboundedSender<LinkCommand>,
        session: SessionId,
        prepare: &OpPrepareBody,
        report: &PreparedReport,
        deadline: Instant,
    ) -> Result<OpOutput, Denial> {
        let (reply, answer) = oneshot::channel();
        let sent = tx.send(LinkCommand::Commit {
            body: OpCommitBody {
                prepare_id: prepare.prepare_id.clone(),
                action_digest: report.action_digest,
            },
            session,
            reply,
        });
        if sent.is_err() {
            return Err(failure(ErrorCode::BrowserNotConnected));
        }
        let commit_wait = deadline
            .saturating_duration_since(Instant::now())
            .max(MIN_COMMIT_WAIT);
        let body = match tokio::time::timeout(commit_wait, answer).await {
            Err(_) | Ok(Err(_)) => return Err(action_unconfirmed()),
            Ok(Ok(body)) => body,
        };
        match (body.error, body.result) {
            (Some(code), _) => Err(failure(code)),
            (None, Some(output)) => Ok(output),
            (None, None) => Err(failure(ErrorCode::Internal)),
        }
    }

    fn follow_output(&self, project: &str, output: &OpOutput) -> Result<(), (ErrorCode, Origin)> {
        let reached = match output {
            OpOutput::Tab(out) => Some((&out.tab, &out.origin)),
            OpOutput::Action(out) if out.effect == ActionEffect::Navigated => {
                Some((&out.tab, &out.origin))
            }
            _ => None,
        };
        if let Some((reached_tab, reached_origin)) = reached {
            self.arrive(project, Op::Navigate, reached_tab, reached_origin)
                .map_err(|code| (code, reached_origin.clone()))?;
        }
        if let OpOutput::ClosedTab(closed) = output {
            self.drop_tab(project, &closed.tab);
        }
        Ok(())
    }

    fn act_link(
        &self,
        project: &str,
    ) -> Result<(mpsc::UnboundedSender<LinkCommand>, SessionId), ErrorCode> {
        let state = self.lock();
        let pairing = state.project_pairing(project).ok_or(ErrorCode::NoSession)?;
        let open = state.project_session(project).ok_or(ErrorCode::NoSession)?;
        let link = state
            .links
            .get(&pairing)
            .ok_or(ErrorCode::BrowserNotConnected)?;
        if open.stopped {
            return Err(ErrorCode::StoppedByUser);
        }
        if open.level != Level::Act {
            return Err(ErrorCode::UpdateExtension);
        }
        Ok((link.tx.clone(), open.session.id().clone()))
    }

    fn still_acting(&self, project: &str, session: &SessionId) -> Result<(), ErrorCode> {
        let mut state = self.lock();
        let (_, open) = session_of(&mut state, project, session).ok_or(ErrorCode::NoSession)?;
        if open.stopped {
            Err(ErrorCode::StoppedByUser)
        } else if open.level != Level::Act {
            Err(ErrorCode::Cancelled)
        } else {
            Ok(())
        }
    }

    fn decide_action(
        &self,
        caller: &Caller,
        prepare: &OpPrepareBody,
        report: &PreparedReport,
        session: &SessionId,
    ) -> Result<Step, Denial> {
        let project = caller.project.as_str();
        let now = Instant::now();
        let mut journal = Vec::new();
        let mut asked = false;
        let mut site = None;
        let step = {
            let mut state = self.lock();
            let (pairing, open) =
                session_of(&mut state, project, session).ok_or(failure(ErrorCode::NoSession))?;
            let check = ActionCheck {
                prepare,
                report,
                policy: &open.policy,
                session: &open.session,
                pii_policy_active: caller.screenshot == ScreenshotAccess::BlockedByPiiPolicy,
            };
            let mut cancel = Vec::new();
            let step = if open.stopped {
                cancel.push(prepare.prepare_id.clone());
                Err(failure(ErrorCode::StoppedByUser))
            } else {
                match open.consents.prepare(&check) {
                    Err(code) => {
                        cancel.push(prepare.prepare_id.clone());
                        Err(failure(code))
                    }
                    Ok(replaced) => {
                        cancel.extend(replaced);
                        match open.consents.decide(&check, now) {
                            ActionVerdict::Commit(source, consent) => {
                                cancel.extend(
                                    open.consents
                                        .invalidate_tab(&prepare.tab)
                                        .into_iter()
                                        .filter(|id| *id != prepare.prepare_id),
                                );
                                Ok(Step::Commit(source, consent))
                            }
                            ActionVerdict::UserStep(step) => {
                                cancel.extend(open.consents.invalidate_tab(&prepare.tab));
                                journal.push(decided(
                                    prepare,
                                    report,
                                    None,
                                    Some(DecisionSource::UserStep),
                                ));
                                Err(step_denial(step, report.step_field.as_deref()))
                            }
                            ActionVerdict::Refuse(code) => {
                                cancel.extend(open.consents.invalidate_tab(&prepare.tab));
                                Err(failure(code))
                            }
                            ActionVerdict::AskSite(origin) => {
                                cancel.extend(open.consents.invalidate_tab(&prepare.tab));
                                site = Some(origin);
                                Ok(Step::AskSite)
                            }
                            ActionVerdict::Pending(consent) => Ok(Step::Wait(consent)),
                            ActionVerdict::Ask(ask) => match ConsentId::new(new_id('k')) {
                                Ok(consent)
                                    if open.consents.request(
                                        &prepare.tab,
                                        consent.clone(),
                                        ask,
                                        now,
                                    ) =>
                                {
                                    asked = true;
                                    journal.push(Event::ConsentPending {
                                        tab: prepare.tab.clone(),
                                        consent: consent.clone(),
                                    });
                                    Ok(Step::Wait(consent))
                                }
                                _ => {
                                    cancel.extend(open.consents.invalidate_tab(&prepare.tab));
                                    Err(failure(ErrorCode::Internal))
                                }
                            },
                        }
                    }
                }
            };
            let task_allowed = match &step {
                Ok(Step::Wait(consent)) => open.consents.task_allowed(consent),
                _ => false,
            };
            if let Some(link) = state.links.get(&pairing) {
                send_cancels(link, session, cancel);
                if let Some(origin) = site {
                    let _ = link.tx.send(LinkCommand::Send {
                        body: Body::SiteRequest(SiteRequestBody { origin }),
                        session: Some(session.clone()),
                    });
                }
                if let Ok(Step::Wait(consent)) = &step {
                    let _ = link.tx.send(LinkCommand::Send {
                        body: Body::ConsentRequest(ConsentRequestBody {
                            consent_id: consent.clone(),
                            prepare_id: prepare.prepare_id.clone(),
                            action_digest: report.action_digest,
                            task_allowed,
                        }),
                        session: Some(session.clone()),
                    });
                }
            }
            step
        };
        for event in journal {
            self.journal_project(project, event);
        }
        if asked {
            (self.consent_waiting)(project);
        }
        step
    }

    async fn await_answer(
        &self,
        project: &str,
        session: &SessionId,
        consent: &ConsentId,
        deadline: Instant,
    ) -> Result<(), Denial> {
        loop {
            let notified = self.answers.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            let settled = {
                let mut state = self.lock();
                let (_, open) = session_of(&mut state, project, session)
                    .ok_or(failure(ErrorCode::NoSession))?;
                open.consents.take_settlement(consent)
            };
            match settled {
                Some(Settlement::Answered(DecisionSource::Denied)) => {
                    return Err(failure(ErrorCode::UserDenied))
                }
                Some(Settlement::Answered(_)) => return Ok(()),
                Some(Settlement::Ended(code)) => return Err(failure(code)),
                None => {}
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() || tokio::time::timeout(left, notified).await.is_err() {
                return Err(action_pending());
            }
        }
    }

    fn cancel_prepared(&self, project: &str, session: &SessionId, prepare_id: &PrepareId) {
        self.cancel(project, session, |_| vec![prepare_id.clone()]);
    }

    fn drop_action(&self, project: &str, session: &SessionId, prepare: &OpPrepareBody) {
        self.cancel(project, session, |open| {
            let mut dropped = open.consents.invalidate_tab(&prepare.tab);
            if !dropped.contains(&prepare.prepare_id) {
                dropped.push(prepare.prepare_id.clone());
            }
            dropped
        });
    }

    fn cancel(
        &self,
        project: &str,
        session: &SessionId,
        prepared: impl FnOnce(&mut OpenSession) -> Vec<PrepareId>,
    ) {
        let mut state = self.lock();
        let Some((pairing, open)) = session_of(&mut state, project, session) else {
            return;
        };
        let ids = prepared(open);
        if let Some(link) = state.links.get(&pairing) {
            send_cancels(link, session, ids);
        }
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
            .project_session_mut(project)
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

    fn read_frames(&self, project: &str, origins: &[Origin]) {
        if let Some(open) = self.lock().project_session_mut(project) {
            open.session.read_frames(origins);
        }
    }

    fn drop_tab(&self, project: &str, tab: &TabRef) {
        let removed = self
            .lock()
            .project_session_mut(project)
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
                acts: open.level == Level::Act,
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
        self.answers.notify_waiters();
        for (project, session, reason) in closed {
            upload::clear_project(&self.uploads, &project);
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

impl State {
    fn project_pairing(&self, project: &str) -> Option<PairingId> {
        self.sessions
            .iter()
            .find(|(_, open)| open.session.project() == project)
            .map(|(pairing, _)| *pairing)
    }

    fn project_session(&self, project: &str) -> Option<&OpenSession> {
        self.sessions
            .values()
            .find(|open| open.session.project() == project)
    }

    fn project_session_mut(&mut self, project: &str) -> Option<&mut OpenSession> {
        self.sessions
            .values_mut()
            .find(|open| open.session.project() == project)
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

fn call_line(
    tool: &str,
    tab: Option<&TabRef>,
    code: Option<ErrorCode>,
    elapsed: Duration,
) -> String {
    format!(
        "browser tool call tool={} tab={} result={} duration_ms={}",
        Tool::from_name(tool).map_or("unknown", Tool::name),
        tab.map_or("-", TabRef::as_str),
        code.map_or("ok", ErrorCode::as_str),
        elapsed.as_millis()
    )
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
    announced: Announced,
) -> Result<(SessionId, OpenSession), ErrorCode> {
    let id = SessionId::new(new_id('s')).map_err(|_| ErrorCode::Internal)?;
    let open = OpenSession {
        session: Session::new(id.clone(), project),
        level: policy.wire(announced.level).0,
        pages: announced
            .acts()
            .then(|| policy.session_pages(announced.screenshots)),
        policy,
        stopped: false,
        consents: ProjectConsents::default(),
    };
    Ok((id, open))
}

fn send_cancels(link: &Link, session: &SessionId, prepared: Vec<PrepareId>) {
    for prepare_id in prepared {
        let _ = link.tx.send(LinkCommand::Send {
            body: Body::OpCancel(OpCancelBody { prepare_id }),
            session: Some(session.clone()),
        });
    }
}

fn new_id(prefix: char) -> String {
    format!("{prefix}{}", uuid::Uuid::new_v4().simple())
}

fn decided(
    prepare: &OpPrepareBody,
    report: &PreparedReport,
    consent: Option<ConsentId>,
    decision: Option<DecisionSource>,
) -> Event {
    let (text_length, files, bytes) = ActionRecord::sizes(&prepare.action);
    Event::ActionDecided(ActionRecord {
        action: ActionName::of(&prepare.action),
        action_kind: report.kind,
        tab: prepare.tab.clone(),
        origin: report.top_origin.clone(),
        consent,
        decision,
        digest: report.action_digest,
        text_length,
        files,
        bytes,
    })
}

fn session_of<'a>(
    state: &'a mut State,
    project: &str,
    session: &SessionId,
) -> Option<(PairingId, &'a mut OpenSession)> {
    state
        .sessions
        .iter_mut()
        .find(|(_, open)| open.session.project() == project && open.session.id() == session)
        .map(|(pairing, open)| (*pairing, open))
}

fn step_denial(step: UserStep, field: Option<&str>) -> Denial {
    match field.map(|field| (field, content_nonce())) {
        Some((field, Ok(nonce))) => field_step_denial(step, field, &nonce),
        _ => user_step_denial(step),
    }
}

fn content_nonce() -> Result<ContentNonce, ErrorCode> {
    random_bytes().map(ContentNonce::new)
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "test assertions may unwrap freely")]
pub(super) mod tests {
    use super::*;
    use crate::browser::journal::test_support::{audit_text, block_audit};
    use crate::browser::pairing::tests::record;
    use serde_json::json;
    use speedwave_browser_policy::{
        BrowserSettings, ConsentMode, SensitivePage, SiteRule, CALL_TIME,
    };
    use speedwave_browser_protocol::{
        ActionKind, ActionOutput, ClosedTabOutput, ConsentAnswer, ExtensionId, JpegImage,
        ReadPageOutput, ScreenshotOutput, SitesMode, SkipReason, SkippedFrame, TabOutput,
        UploadFile, UserStep,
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
                consent_waiting: Arc::new(|_: &str| {}),
                screenshots_requested: Arc::new(|_: &str, _: &Origin| {}),
                stage_upload: no_uploads(),
                call_time: CALL_TIME,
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

    fn no_uploads() -> StageUpload {
        Arc::new(|_: &str, files: &[ProjectFile]| {
            Err((
                UploadRefusal::Missing,
                files
                    .first()
                    .map(|f| f.as_str().to_string())
                    .unwrap_or_default(),
            ))
        })
    }

    fn projects(names: &[&str]) -> BTreeSet<String> {
        names.iter().map(|name| (*name).to_string()).collect()
    }

    fn pairing(id: u8) -> PairingId {
        PairingId::new([id; 16])
    }

    pub(in crate::browser) fn without_screenshots(level: Level) -> Announced {
        Announced {
            level,
            screenshots: false,
        }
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
        channel.attach_link(
            pairing(id),
            u64::from(id),
            tx,
            without_screenshots(Level::Browse),
            &[],
        );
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
                LinkCommand::Prepare { .. } => "op.prepare".into(),
                LinkCommand::Commit { .. } => "op.commit".into(),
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

    fn refusal_under(code: ErrorCode, policy: &ProjectPolicy) -> String {
        text(&error_result(&refusal_in(code, policy)))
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
            channel.attach_link(
                pairing(id),
                u64::from(id),
                tx,
                without_screenshots(Level::Browse),
                &[],
            );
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
        channel.attach_link(
            pairing(1),
            9,
            tx,
            without_screenshots(Level::Browse),
            &[session],
        );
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
            unknown.contains(
                "listTabs, readPage, screenshot, navigate, openTab, closeTab, scroll, click, type, \
                 select, pressKey, hover, wait, dialogRespond and upload"
            ),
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

    fn unwrapped(result: &Value) -> (String, String) {
        let text = result["structuredContent"]["text"].as_str().unwrap();
        let (start, rest) = text.split_once('\n').unwrap();
        let nonce = start
            .strip_prefix("<untrusted-page-text-")
            .and_then(|n| n.strip_suffix('>'))
            .unwrap();
        let inner = rest
            .strip_suffix(&format!("\n</untrusted-page-text-{nonce}>"))
            .unwrap();
        (nonce.to_string(), inner.to_string())
    }

    #[tokio::test]
    async fn every_tool_call_logs_one_line_with_the_tool_tab_result_and_time_and_no_content() {
        let tmp = tempfile::tempdir().unwrap();
        let channel = channel(tmp.path());
        let rx = session_with_tab(&channel);
        let answering = answer(
            rx,
            vec![
                OpOutput::ListTabs(speedwave_browser_protocol::ListTabsOutput {
                    tabs: vec![speedwave_browser_protocol::TabInfo {
                        tab: TabRef::new("t1").unwrap(),
                        title: "SENTINEL-997-title".into(),
                        origin: Origin::new("https://a.example").unwrap(),
                    }],
                }),
                OpOutput::ReadPage(ReadPageOutput {
                    tab: TabRef::new("t1").unwrap(),
                    origin: Origin::new("https://a.example").unwrap(),
                    text: "SENTINEL-997-page".into(),
                    cursor: None,
                    skipped_frames: vec![],
                    frame_origins: Vec::new(),
                }),
            ],
        );
        let mut lines = Vec::new();
        for (tool, args) in [
            ("listTabs", json!({})),
            ("readPage", json!({"tabRef": "t1"})),
            (
                "navigate",
                json!({"tabRef": "t1", "url": "https://a.example/SENTINEL-997-url?q=SENTINEL-997-query#SENTINEL-997-fragment"}),
            ),
            (
                "type",
                json!({"tabRef": "t1", "ref": "e1", "text": "SENTINEL-997-typed"}),
            ),
            ("SENTINEL-997-tool", json!({"tabRef": "t1"})),
        ] {
            let (_, line) = channel.logged_call(&demo(), tool, &args).await;
            lines.push(line);
        }
        answering.await.unwrap();
        for line in &lines {
            assert!(!line.contains("SENTINEL-997"), "{line}");
            assert!(!line.contains("a.example"), "{line}");
        }
        let shape = |line: &str| {
            let (head, ms) = line.rsplit_once(" duration_ms=").unwrap();
            assert!(ms.parse::<u128>().is_ok(), "{line}");
            head.to_string()
        };
        assert_eq!(
            lines.iter().map(|line| shape(line)).collect::<Vec<_>>(),
            [
                "browser tool call tool=listTabs tab=- result=ok",
                "browser tool call tool=readPage tab=t1 result=ok",
                "browser tool call tool=navigate tab=- result=BROWSE_DISABLED",
                "browser tool call tool=type tab=- result=ACT_DISABLED",
                "browser tool call tool=unknown tab=- result=UNKNOWN_OP",
            ]
        );
    }

    #[tokio::test]
    async fn every_read_wraps_its_text_with_a_fresh_nonce() {
        let tmp = tempfile::tempdir().unwrap();
        let channel = channel(tmp.path());
        let rx = session_with_tab(&channel);
        let page = || {
            OpOutput::ReadPage(ReadPageOutput {
                tab: TabRef::new("t1").unwrap(),
                origin: Origin::new("https://a.example").unwrap(),
                text: "same page".into(),
                cursor: None,
                skipped_frames: vec![],
                frame_origins: Vec::new(),
            })
        };
        let answering = answer(rx, vec![page(), page()]);
        let first = channel
            .call(&demo(), "readPage", &json!({"tabRef": "t1"}))
            .await;
        let second = channel
            .call(&demo(), "readPage", &json!({"tabRef": "t1"}))
            .await;
        answering.await.unwrap();
        let (first_nonce, first_text) = unwrapped(&first);
        let (second_nonce, second_text) = unwrapped(&second);
        assert_eq!(
            (first_text.as_str(), second_text.as_str()),
            ("same page", "same page")
        );
        assert_eq!(first_nonce.len(), 32);
        assert!(first_nonce.bytes().all(|b| (b'a'..=b'p').contains(&b)));
        assert_ne!(first_nonce, second_nonce);
    }

    fn shot(tab: &str) -> OpOutput {
        OpOutput::Screenshot(ScreenshotOutput {
            tab: TabRef::new(tab).unwrap(),
            origin: Origin::new("https://a.example").unwrap(),
            image: JpegImage::new("_9j_2w").unwrap(),
            width: 4,
            height: 2,
            masked: 1,
            frame_origins: Vec::new(),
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
        assert_eq!(unwrapped(&result).1, "part two");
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
            frame_origins: Vec::new(),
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
                        work_from_screenshots: false,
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
        requests: Shared<Vec<(String, String)>>,
        waits: Arc<std::sync::atomic::AtomicUsize>,
    }

    fn browsing(tmp: &std::path::Path, start: ProjectPolicy, approve: bool) -> Browsing {
        browsing_within(tmp, start, approve, CALL_TIME)
    }

    fn browsing_within(
        tmp: &std::path::Path,
        start: ProjectPolicy,
        approve: bool,
        call_time: CallTime,
    ) -> Browsing {
        let policy = Arc::new(StdMutex::new(start));
        let approvals = Arc::new(StdMutex::new(Vec::new()));
        let requests = Arc::new(StdMutex::new(Vec::new()));
        let waits = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let read = Arc::clone(&policy);
        let seen = Arc::clone(&approvals);
        let requested = Arc::clone(&requests);
        let counter = Arc::clone(&waits);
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
                consent_waiting: Arc::new(move |_: &str| {
                    counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                }),
                screenshots_requested: Arc::new(move |project: &str, origin: &Origin| {
                    requested
                        .lock()
                        .unwrap()
                        .push((project.to_string(), origin.as_str().to_string()));
                }),
                stage_upload: no_uploads(),
                call_time,
            },
        );
        Browsing {
            channel,
            policy,
            approvals,
            requests,
            waits,
        }
    }

    fn browse_link(
        channel: &Channel,
        announced: Level,
    ) -> (mpsc::UnboundedReceiver<LinkCommand>, SessionId) {
        let (tx, mut rx) = mpsc::unbounded_channel();
        channel.attach_link(pairing(1), 1, tx, without_screenshots(announced), &[]);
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
        b.channel
            .attach_link(pairing(1), 1, tx, without_screenshots(Level::Browse), &[]);
        let grant = b.channel.request_session(&pairing(1), "demo").unwrap();
        assert_eq!(grant.level, Level::Browse);
        assert_eq!(rules(&grant.sites), ["*.example.com"]);

        let (tx, mut rx) = mpsc::unbounded_channel();
        b.channel
            .attach_link(pairing(2), 2, tx, without_screenshots(Level::View), &[]);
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
        let (mut rx, _) = browse_link(&b.channel, Level::Browse);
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

    #[test]
    fn act_saved_without_a_connection_stays_below_act_for_an_extension_that_cannot_act() {
        let tmp = tempfile::tempdir().unwrap();
        let b = browsing(
            tmp.path(),
            act_policy(ConsentMode::Relaxed, true, &[]),
            false,
        );
        assert!(!b.channel.act_available());
        let (tx, _rx) = mpsc::unbounded_channel();
        b.channel
            .attach_link(pairing(1), 1, tx, without_screenshots(Level::Browse), &[]);
        assert!(!b.channel.act_available());
        let grant = b.channel.request_session(&pairing(1), "demo").unwrap();
        assert_eq!(grant.level, Level::Browse);
        assert_eq!(
            b.channel.act_link("demo").err(),
            Some(ErrorCode::UpdateExtension)
        );
    }

    #[test]
    fn the_session_carries_the_consent_mode_and_a_changed_one_reaches_the_extension() {
        let tmp = tempfile::tempdir().unwrap();
        let b = browsing(
            tmp.path(),
            act_policy(ConsentMode::Careful, false, &[]),
            false,
        );
        let (tx, mut rx) = mpsc::unbounded_channel();
        b.channel
            .attach_link(pairing(1), 1, tx, without_screenshots(Level::Act), &[]);
        let grant = b.channel.request_session(&pairing(1), "demo").unwrap();
        assert_eq!(grant.consent, WireConsent::Ask);
        let _ = policies(&mut rx);
        b.channel.refresh_policies();
        assert!(policies(&mut rx).is_empty(), "nothing changed");
        *b.policy.lock().unwrap() = act_policy(ConsentMode::Relaxed, false, &[]);
        b.channel.refresh_policies();
        let sent = policies(&mut rx);
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].consent, WireConsent::Relaxed);
        assert_eq!(sent[0].level, Level::Act);
    }

    #[tokio::test]
    async fn a_tool_call_sends_the_current_policy_before_the_op() {
        let tmp = tempfile::tempdir().unwrap();
        let b = browsing(tmp.path(), browse(&["*.example.com"]), false);
        let (mut rx, _) = browse_link(&b.channel, Level::Browse);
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
        let (mut rx, _) = browse_link(&b.channel, Level::Browse);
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
        let (rx, _) = browse_link(&b.channel, Level::Browse);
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
        let (rx, _) = browse_link(&b.channel, Level::Browse);
        let (result, _) = answered(
            &b,
            rx,
            "navigate",
            json!({"tabRef": "t1", "linkRef": "e1"}),
            reached("t1", "https://evil.test"),
        )
        .await;
        assert_eq!(
            text(&result),
            refusal_under(ErrorCode::OriginNotAllowed, &browse(&["*.example.com"]))
        );
        assert_eq!(sessions(&b.channel)[0].2, 0, "the tab left the session");
        let journal = audit(tmp.path(), "demo");
        assert_eq!(journal.matches("\"kind\":\"tab.removed\"").count(), 1);
        assert!(journal.contains("\"outcome\":\"ORIGIN_NOT_ALLOWED\""));
    }

    #[tokio::test]
    async fn a_url_the_model_built_never_reaches_the_browser() {
        let tmp = tempfile::tempdir().unwrap();
        let b = browsing(tmp.path(), browse(&["https://a.example.com"]), false);
        let (mut rx, _) = browse_link(&b.channel, Level::Browse);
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
        let (rx, _) = browse_link(&b.channel, Level::Browse);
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
        b.channel
            .attach_link(pairing(1), 3, tx, without_screenshots(Level::Browse), &[]);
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
        let (rx, _) = browse_link(&b.channel, Level::Browse);
        let (result, _) = answered(
            &b,
            rx,
            "openTab",
            json!({"tabRef": "t1", "linkRef": "e4"}),
            reached("t2", "https://evil.test"),
        )
        .await;
        assert_eq!(
            text(&result),
            refusal_under(ErrorCode::OriginNotAllowed, &browse(&["*.example.com"]))
        );
        assert_eq!(sessions(&b.channel)[0].2, 1);
    }

    #[tokio::test]
    async fn a_scroll_that_ends_on_another_origin_drops_the_tab() {
        let tmp = tempfile::tempdir().unwrap();
        let b = browsing(tmp.path(), browse(&["*.example.com"]), false);
        let (rx, _) = browse_link(&b.channel, Level::Browse);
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
        let (mut rx, session) = browse_link(&b.channel, Level::Browse);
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
                frame_origins: Vec::new(),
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
                frame_origins: Vec::new(),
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
        let (_rx, session) = browse_link(&b.channel, Level::Browse);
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
        let (mut rx, session) = browse_link(&b.channel, Level::Browse);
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
    fn a_request_to_work_from_screenshots_changes_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let b = browsing(tmp.path(), screenshots_policy(), true);
        let (tx, mut rx) = mpsc::unbounded_channel();
        b.channel.attach_link(
            pairing(1),
            1,
            tx,
            Announced {
                level: Level::Act,
                screenshots: true,
            },
            &[],
        );
        let session = b.channel.request_session(&pairing(1), "demo").unwrap().id;
        drain(&mut rx);
        let sessions_before = sessions(&b.channel);
        let journal_before = audit(tmp.path(), "demo");
        b.channel.event(
            &pairing(1),
            Some(&session),
            EventBody {
                kind: EventKind::ScreenshotsRequest,
                tab: None,
                origin: Some(Origin::new("https://euc-excel.officeapps.live.com").unwrap()),
                title: None,
                blocker: None,
            },
        );
        assert!(b.approvals.lock().unwrap().is_empty(), "no config write");
        assert!(drain(&mut rx).is_empty(), "no policy or pages sent");
        assert_eq!(sessions(&b.channel), sessions_before);
        assert_eq!(audit(tmp.path(), "demo"), journal_before);
    }

    #[test]
    fn a_request_to_work_from_screenshots_reaches_desktop_with_its_project_and_origin() {
        let tmp = tempfile::tempdir().unwrap();
        let b = browsing(tmp.path(), screenshots_policy(), true);
        let (tx, mut rx) = mpsc::unbounded_channel();
        b.channel.attach_link(
            pairing(1),
            1,
            tx,
            Announced {
                level: Level::Act,
                screenshots: true,
            },
            &[],
        );
        let session = b.channel.request_session(&pairing(1), "demo").unwrap().id;
        drain(&mut rx);
        b.channel.event(
            &pairing(1),
            Some(&session),
            screenshots_request(Some("https://euc-excel.officeapps.live.com")),
        );
        assert_eq!(
            *b.requests.lock().unwrap(),
            [(
                "demo".to_string(),
                "https://euc-excel.officeapps.live.com".to_string()
            )]
        );
    }

    #[test]
    fn a_request_to_work_from_screenshots_outside_the_open_session_or_without_an_origin_is_dropped()
    {
        let tmp = tempfile::tempdir().unwrap();
        let b = browsing(tmp.path(), screenshots_policy(), true);
        let (tx, mut rx) = mpsc::unbounded_channel();
        b.channel.attach_link(
            pairing(1),
            1,
            tx,
            Announced {
                level: Level::Act,
                screenshots: true,
            },
            &[],
        );
        b.channel.event(
            &pairing(1),
            None,
            screenshots_request(Some("https://euc-excel.officeapps.live.com")),
        );
        let session = b.channel.request_session(&pairing(1), "demo").unwrap().id;
        drain(&mut rx);
        b.channel
            .event(&pairing(1), Some(&session), screenshots_request(None));
        assert!(b.requests.lock().unwrap().is_empty());
    }

    fn screenshots_request(origin: Option<&str>) -> EventBody {
        EventBody {
            kind: EventKind::ScreenshotsRequest,
            tab: None,
            origin: origin.map(|o| Origin::new(o).unwrap()),
            title: None,
            blocker: None,
        }
    }

    fn site_approval(origin: &str) -> EventBody {
        EventBody {
            kind: EventKind::SiteApproved,
            tab: None,
            origin: Some(Origin::new(origin).unwrap()),
            title: None,
            blocker: None,
        }
    }

    async fn next_op(
        rx: &mut mpsc::UnboundedReceiver<LinkCommand>,
    ) -> (OpCallBody, oneshot::Sender<OpResultBody>) {
        loop {
            match rx.recv().await {
                Some(LinkCommand::OpCall { body, reply, .. }) => return (body, reply),
                Some(_) => {}
                None => panic!("the link closed before an op.call"),
            }
        }
    }

    fn pending() -> OpResultBody {
        OpResultBody {
            result: None,
            error: Some(ErrorCode::ConsentPending),
        }
    }

    #[tokio::test]
    async fn a_new_site_in_ask_mode_waits_for_the_approval_notifies_once_and_sends_the_built_address_marked_each_time(
    ) {
        let tmp = tempfile::tempdir().unwrap();
        let b = browsing(
            tmp.path(),
            policy(
                BrowserLevel::Browse,
                SitesMode::Ask,
                &["https://a.example.com"],
            ),
            true,
        );
        let (mut rx, session) = browse_link(&b.channel, Level::Act);
        let args = json!({"tabRef": "t1", "url": "https://new.test/search?q=1"});
        let caller = Arc::clone(&b.channel);
        let sent = args.clone();
        let call = tokio::spawn(async move { caller.call(&demo(), "navigate", &sent).await });
        let (first, reply) = next_op(&mut rx).await;
        assert_eq!(
            first.url.as_ref().map(|u| u.as_str()),
            Some("https://new.test/search?q=1")
        );
        assert!(first.new_site);
        reply.send(pending()).unwrap();
        while b.waits.load(std::sync::atomic::Ordering::SeqCst) == 0 {
            tokio::task::yield_now().await;
        }
        *b.policy.lock().unwrap() = policy(
            BrowserLevel::Browse,
            SitesMode::Ask,
            &["https://a.example.com", "https://new.test"],
        );
        b.channel.event(
            &pairing(1),
            Some(&session),
            site_approval("https://new.test"),
        );
        let (again, reply) = next_op(&mut rx).await;
        assert_eq!(again.url, first.url);
        assert!(
            again.new_site,
            "the extension checks the Allow of this address"
        );
        reply
            .send(OpResultBody {
                result: Some(reached("t1", "https://new.test")),
                error: None,
            })
            .unwrap();
        let result = call.await.unwrap();
        assert_eq!(
            result["structuredContent"],
            json!({"tabRef": "t1", "origin": "https://new.test"})
        );
        assert_eq!(b.waits.load(std::sync::atomic::Ordering::SeqCst), 1);
        let caller = Arc::clone(&b.channel);
        let repeated = tokio::spawn(async move { caller.call(&demo(), "navigate", &args).await });
        let (third, reply) = next_op(&mut rx).await;
        assert!(
            third.new_site,
            "a repeat needs another Allow of the address"
        );
        reply
            .send(OpResultBody {
                result: None,
                error: Some(ErrorCode::ConsentDenied),
            })
            .unwrap();
        assert_eq!(
            text(&repeated.await.unwrap()),
            refusal(ErrorCode::ConsentDenied)
        );
    }

    #[tokio::test]
    async fn a_site_denied_in_chrome_ends_the_wait_and_the_call_answers_consent_denied() {
        let tmp = tempfile::tempdir().unwrap();
        let b = browsing(
            tmp.path(),
            policy(
                BrowserLevel::Browse,
                SitesMode::Ask,
                &["https://a.example.com"],
            ),
            true,
        );
        let (mut rx, session) = browse_link(&b.channel, Level::Act);
        let caller = Arc::clone(&b.channel);
        let call = tokio::spawn(async move {
            caller
                .call(
                    &demo(),
                    "navigate",
                    &json!({"tabRef": "t1", "url": "https://new.test/a?q=1"}),
                )
                .await
        });
        let (_, reply) = next_op(&mut rx).await;
        reply.send(pending()).unwrap();
        while b.waits.load(std::sync::atomic::Ordering::SeqCst) == 0 {
            tokio::task::yield_now().await;
        }
        b.channel.event(
            &pairing(1),
            Some(&session),
            EventBody {
                kind: EventKind::SiteDenied,
                ..site_approval("https://new.test")
            },
        );
        let (_, reply) = next_op(&mut rx).await;
        reply
            .send(OpResultBody {
                result: None,
                error: Some(ErrorCode::ConsentDenied),
            })
            .unwrap();
        assert_eq!(
            text(&call.await.unwrap()),
            refusal(ErrorCode::ConsentDenied)
        );
        assert!(b.approvals.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn addresses_in_flight_when_their_site_is_approved_are_sent_again_marked() {
        let tmp = tempfile::tempdir().unwrap();
        let b = browsing(
            tmp.path(),
            policy(
                BrowserLevel::Browse,
                SitesMode::Ask,
                &["https://a.example.com"],
            ),
            true,
        );
        let (mut rx, session) = browse_link(&b.channel, Level::Act);
        let mut calls = Vec::new();
        let mut replies = Vec::new();
        for url in ["https://new.test/a?q=1", "https://new.test/export?d=2"] {
            let caller = Arc::clone(&b.channel);
            let args = json!({"tabRef": "t1", "url": url});
            calls.push(tokio::spawn(async move {
                caller.call(&demo(), "navigate", &args).await
            }));
            let (body, reply) = next_op(&mut rx).await;
            assert!(body.new_site, "{url}");
            replies.push(reply);
        }
        *b.policy.lock().unwrap() = policy(
            BrowserLevel::Browse,
            SitesMode::Ask,
            &["https://a.example.com", "https://new.test"],
        );
        b.channel.event(
            &pairing(1),
            Some(&session),
            site_approval("https://new.test"),
        );
        for reply in replies {
            reply.send(pending()).unwrap();
        }
        let mut retried = Vec::new();
        for _ in 0..2 {
            let (body, reply) = next_op(&mut rx).await;
            assert!(body.new_site, "{:?}", body.url);
            retried.push(body.url.map(|u| u.as_str().to_string()));
            reply
                .send(OpResultBody {
                    result: None,
                    error: Some(ErrorCode::ConsentDenied),
                })
                .unwrap();
        }
        retried.sort();
        assert_eq!(
            retried,
            [
                Some("https://new.test/a?q=1".to_string()),
                Some("https://new.test/export?d=2".to_string())
            ]
        );
        for call in calls {
            call.await.unwrap();
        }
    }

    #[tokio::test]
    async fn an_unanswered_site_approval_ends_the_call_with_the_retry_text_and_a_retry_waits_without_a_new_notification(
    ) {
        let tmp = tempfile::tempdir().unwrap();
        let b = browsing_within(
            tmp.path(),
            policy(
                BrowserLevel::Browse,
                SitesMode::Ask,
                &["https://a.example.com"],
            ),
            true,
            CallTime {
                total: Duration::from_millis(400),
                commit_reserve: Duration::from_millis(200),
            },
        );
        let (mut rx, _session) = browse_link(&b.channel, Level::Browse);
        let args = json!({"tabRef": "t1", "linkRef": "e3"});
        for round in 0..2 {
            let caller = Arc::clone(&b.channel);
            let sent = args.clone();
            let call = tokio::spawn(async move { caller.call(&demo(), "navigate", &sent).await });
            let (_, reply) = next_op(&mut rx).await;
            reply.send(pending()).unwrap();
            let result = call.await.unwrap();
            assert_eq!(result["isError"], json!(true), "{round}");
            assert!(
                text(&result).contains("without ending your reply"),
                "{round}: {result}"
            );
        }
        assert_eq!(b.waits.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn in_list_mode_an_address_on_a_new_site_is_refused_with_the_list_mode_text_before_any_op(
    ) {
        let tmp = tempfile::tempdir().unwrap();
        let b = browsing(tmp.path(), browse(&["https://a.example.com"]), false);
        let (mut rx, _session) = browse_link(&b.channel, Level::Browse);
        let result = b
            .channel
            .call(
                &demo(),
                "navigate",
                &json!({"tabRef": "t1", "url": "https://new.test/"}),
            )
            .await;
        assert!(
            text(&result).contains("the project is in list mode"),
            "{result}"
        );
        assert!(text(&result).contains("Ask about new sites"), "{result}");
        assert!(!drain(&mut rx).iter().any(|c| c == "op.call"));
        assert_eq!(b.waits.load(std::sync::atomic::Ordering::SeqCst), 0);
    }

    #[test]
    fn a_refused_approval_still_sends_the_policy_so_the_extension_withdraws_it() {
        let tmp = tempfile::tempdir().unwrap();
        let b = browsing(tmp.path(), browse(&["https://a.example.com"]), false);
        let (mut rx, session) = browse_link(&b.channel, Level::Browse);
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
        let (_rx, session) = browse_link(&b.channel, Level::Browse);
        b.channel.event(
            &pairing(1),
            Some(&session),
            event(EventKind::DownloadBlocked, "t1", None),
        );
        assert!(audit(tmp.path(), "demo").contains("\"kind\":\"download.blocked\",\"tab\":\"t1\""));
    }

    const ACT_SITE: &str = "https://a.example.com";

    fn act_policy(consent: ConsentMode, trusted: bool, pages: &[&str]) -> ProjectPolicy {
        ProjectPolicy::new(
            &BrowserSettings {
                level: BrowserLevel::Act,
                sites: SitesMode::List,
                allowlist: vec![SiteRule {
                    site: ACT_SITE.into(),
                    build_urls: false,
                    trusted,
                    work_from_screenshots: false,
                }],
                consent,
                sensitive_pages: pages
                    .iter()
                    .map(|p| SensitivePage::new(p).unwrap())
                    .collect(),
                ..BrowserSettings::default()
            },
            false,
        )
    }

    struct Acting {
        channel: Arc<Channel>,
        policy: Shared<ProjectPolicy>,
        asked: Arc<std::sync::atomic::AtomicUsize>,
        staged: Shared<Vec<String>>,
        session: SessionId,
        seen: Shared<Vec<String>>,
        requests: mpsc::UnboundedReceiver<ConsentRequestBody>,
        prepares: Shared<Vec<OpPrepareBody>>,
        cancelled: Shared<Vec<PrepareId>>,
    }

    struct Script {
        kind: ActionKind,
        user_step: Option<UserStep>,
        step_field: Option<String>,
        output: Option<OpOutput>,
        silent_prepare: bool,
        silent_commit: bool,
        reply_id: Option<PrepareId>,
        call_output: Option<OpOutput>,
    }

    fn script(kind: ActionKind) -> Script {
        Script {
            kind,
            user_step: None,
            step_field: None,
            output: None,
            silent_prepare: false,
            silent_commit: false,
            reply_id: None,
            call_output: None,
        }
    }

    fn acting(tmp: &std::path::Path, start: ProjectPolicy, script: Script) -> Acting {
        let policy = Arc::new(StdMutex::new(start));
        let read = Arc::clone(&policy);
        let asked = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counter = Arc::clone(&asked);
        let staged = Arc::new(StdMutex::new(Vec::new()));
        let staging = Arc::clone(&staged);
        let uploads = upload::uploads_root(&tmp.join("browser")).join("demo");
        let channel = channel_with(
            tmp,
            Hooks {
                ner_gate: Arc::new(|_: &str| false),
                policy_of: Arc::new(move |_: &str| read.lock().unwrap().clone()),
                approve_site: Arc::new(|_: &str, _: &Origin| false),
                consent_waiting: Arc::new(move |_: &str| {
                    counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                }),
                screenshots_requested: Arc::new(|_: &str, _: &Origin| {}),
                stage_upload: Arc::new(move |_: &str, files: &[ProjectFile]| {
                    let mut seen = staging.lock().unwrap();
                    files
                        .iter()
                        .map(|f| {
                            seen.push(f.as_str().to_string());
                            if f.as_str() == "big.bin" {
                                return Err((UploadRefusal::TooLarge, f.as_str().to_string()));
                            }
                            Ok(StagedUpload {
                                file: UploadFile {
                                    path: uploads
                                        .join("k")
                                        .join(f.as_str().replace('/', "_"))
                                        .to_string_lossy()
                                        .into_owned(),
                                    bytes: 52_311,
                                },
                                dir: uploads.clone(),
                                content: vec![7; 52_311],
                            })
                        })
                        .collect()
                }),
                call_time: CallTime {
                    total: Duration::from_secs(3),
                    commit_reserve: Duration::from_secs(1),
                },
            },
        );
        let (tx, mut rx) = mpsc::unbounded_channel();
        channel.attach_link(pairing(1), 1, tx, without_screenshots(Level::Act), &[]);
        assert_eq!(drain(&mut rx), ["project.active"]);
        let grant = channel.request_session(&pairing(1), "demo").unwrap();
        assert_eq!(grant.level, Level::Act);
        assert!(grant.pages.is_some());
        let session = grant.id;
        channel.event(
            &pairing(1),
            Some(&session),
            event(EventKind::TabAdded, "t1", Some(ACT_SITE)),
        );
        let seen = Arc::new(StdMutex::new(Vec::new()));
        let prepares = Arc::new(StdMutex::new(Vec::new()));
        let cancelled = Arc::new(StdMutex::new(Vec::new()));
        let (requests_tx, requests) = mpsc::unbounded_channel();
        tokio::spawn(extension(
            rx,
            session.clone(),
            script,
            Recorded {
                seen: Arc::clone(&seen),
                prepares: Arc::clone(&prepares),
                cancelled: Arc::clone(&cancelled),
            },
            requests_tx,
        ));
        Acting {
            channel,
            policy,
            asked,
            staged,
            session,
            seen,
            requests,
            prepares,
            cancelled,
        }
    }

    struct Recorded {
        seen: Shared<Vec<String>>,
        prepares: Shared<Vec<OpPrepareBody>>,
        cancelled: Shared<Vec<PrepareId>>,
    }

    async fn extension(
        mut rx: mpsc::UnboundedReceiver<LinkCommand>,
        session: SessionId,
        script: Script,
        recorded: Recorded,
        requests: mpsc::UnboundedSender<ConsentRequestBody>,
    ) {
        let Recorded {
            seen,
            prepares,
            cancelled,
        } = recorded;
        let origin = Origin::new(ACT_SITE).unwrap();
        let mut unanswered = Vec::new();
        let mut unanswered_prepares = Vec::new();
        while let Some(command) = rx.recv().await {
            match command {
                LinkCommand::Prepare { body, reply, .. } => {
                    seen.lock().unwrap().push("op.prepare".into());
                    prepares.lock().unwrap().push(body.clone());
                    if script.silent_prepare {
                        unanswered_prepares.push(reply);
                        continue;
                    }
                    let basis = speedwave_browser_protocol::Digest::new([3; 32]);
                    let _ = reply.send(OpPreparedBody {
                        prepare_id: script
                            .reply_id
                            .clone()
                            .unwrap_or_else(|| body.prepare_id.clone()),
                        report: Some(PreparedReport {
                            kind: script.kind,
                            user_step: script.user_step,
                            top_origin: origin.clone(),
                            frame_origin: origin.clone(),
                            destination_origin: None,
                            basis_digest: basis,
                            action_digest: body.action_digest(&session, &basis),
                            step_field: script.step_field.clone(),
                        }),
                        error: None,
                    });
                }
                LinkCommand::Commit { reply, .. } => {
                    seen.lock().unwrap().push("op.commit".into());
                    if script.silent_commit {
                        unanswered.push(reply);
                        continue;
                    }
                    let output = script.output.clone().unwrap_or_else(|| {
                        OpOutput::Action(ActionOutput {
                            tab: TabRef::new("t1").unwrap(),
                            origin: origin.clone(),
                            effect: ActionEffect::None,
                            selected: None,
                            dialog: None,
                            target: None,
                            length_before: None,
                            length_after: None,
                            frame_origin: None,
                            control: None,
                        })
                    });
                    let _ = reply.send(OpResultBody {
                        result: Some(output),
                        error: None,
                    });
                }
                LinkCommand::Send { body, .. } => {
                    seen.lock().unwrap().push(body.frame_type().as_str().into());
                    match body {
                        Body::ConsentRequest(request) => {
                            let _ = requests.send(request);
                        }
                        Body::OpCancel(cancel) => cancelled.lock().unwrap().push(cancel.prepare_id),
                        _ => {}
                    }
                }
                LinkCommand::OpCall { reply, .. } => {
                    seen.lock().unwrap().push("op.call".into());
                    if let Some(output) = script.call_output.clone() {
                        let _ = reply.send(OpResultBody {
                            result: Some(output),
                            error: None,
                        });
                    }
                }
                LinkCommand::Close => break,
            }
        }
    }

    impl Acting {
        fn call(&self, tool: &'static str, args: Value) -> tokio::task::JoinHandle<Value> {
            let channel = Arc::clone(&self.channel);
            tokio::spawn(async move { channel.call(&demo(), tool, &args).await })
        }

        fn answer(&self, request: &ConsentRequestBody, answer: ConsentAnswer) {
            self.channel.consent_answer(
                &pairing(1),
                Some(&self.session),
                ConsentAnswerBody {
                    consent_id: request.consent_id.clone(),
                    action_digest: request.action_digest,
                    answer,
                },
            );
        }

        fn seen(&self) -> Vec<String> {
            self.seen.lock().unwrap().clone()
        }

        fn count(&self, frame: &str) -> usize {
            self.seen().iter().filter(|f| *f == frame).count()
        }
    }

    fn click_args() -> Value {
        json!({"tabRef": "t1", "ref": "e31"})
    }

    #[tokio::test]
    async fn an_act_link_gets_the_pages_right_after_the_session_open() {
        let tmp = tempfile::tempdir().unwrap();
        let b = browsing(
            tmp.path(),
            act_policy(
                ConsentMode::Careful,
                false,
                &["gitlab.example.com/-/user_settings/*"],
            ),
            false,
        );
        let (tx, mut rx) = mpsc::unbounded_channel();
        b.channel
            .attach_link(pairing(1), 1, tx, without_screenshots(Level::Act), &[]);
        b.channel.open_session(&pairing(1)).unwrap();
        assert_eq!(
            drain(&mut rx),
            ["project.active", "session.open", "session.pages"]
        );
        let grant = b.channel.request_session(&pairing(1), "demo").unwrap();
        let pages = grant.pages.unwrap();
        assert!(pages.show_actions);
        assert_eq!(pages.sensitive_pages.len(), 1);
        *b.policy.lock().unwrap() = act_policy(ConsentMode::Careful, false, &[]);
        b.channel.refresh_policies();
        let mut sent = Vec::new();
        while let Ok(command) = rx.try_recv() {
            if let LinkCommand::Send {
                body: Body::SessionPages(pages),
                ..
            } = command
            {
                sent.push(pages);
            }
        }
        assert_eq!(sent.len(), 1, "the changed list goes out once");
        assert!(sent[0].sensitive_pages.is_empty());
        let (tx, mut stage_one) = mpsc::unbounded_channel();
        b.channel
            .attach_link(pairing(2), 2, tx, without_screenshots(Level::Browse), &[]);
        b.channel
            .set_projects(Some("other".into()), projects(&["demo", "other"]));
        b.channel.open_session(&pairing(2)).unwrap();
        assert!(!drain(&mut stage_one).contains(&"session.pages".to_string()));
    }

    fn screenshots_policy() -> ProjectPolicy {
        ProjectPolicy::new(
            &BrowserSettings {
                level: BrowserLevel::Act,
                sites: SitesMode::List,
                screenshot: true,
                allowlist: vec![SiteRule {
                    site: ACT_SITE.into(),
                    build_urls: false,
                    trusted: false,
                    work_from_screenshots: true,
                }],
                ..BrowserSettings::default()
            },
            false,
        )
    }

    #[tokio::test]
    async fn only_an_extension_that_works_from_screenshots_gets_the_sites_that_do() {
        let sites = |screenshots: bool| {
            let tmp = tempfile::tempdir().unwrap();
            let b = browsing(tmp.path(), screenshots_policy(), false);
            let (tx, _rx) = mpsc::unbounded_channel();
            b.channel.attach_link(
                pairing(1),
                1,
                tx,
                Announced {
                    level: Level::Act,
                    screenshots,
                },
                &[],
            );
            let grant = b.channel.request_session(&pairing(1), "demo").unwrap();
            grant
                .pages
                .unwrap()
                .work_from_screenshots
                .iter()
                .map(|o| o.as_str().to_string())
                .collect::<Vec<_>>()
        };
        assert_eq!(sites(true), [ACT_SITE]);
        assert!(sites(false).is_empty());
    }

    #[tokio::test]
    async fn a_screen_call_reaches_only_an_extension_that_works_from_screenshots() {
        let tmp = tempfile::tempdir().unwrap();
        let a = acting(
            tmp.path(),
            screenshots_policy(),
            script(ActionKind::Interact),
        );
        let result = a
            .call("click", json!({"tabRef": "t1", "coordinate": [812, 433]}))
            .await
            .unwrap();
        assert_eq!(text(&result), refusal(ErrorCode::UpdateExtension));
        assert!(a.seen().is_empty(), "{:?}", a.seen());
    }

    #[tokio::test]
    async fn an_extension_without_the_act_level_reads_no_page_while_sensitive_pages_are_set() {
        let tmp = tempfile::tempdir().unwrap();
        let mut start = act_policy(ConsentMode::Careful, false, &["a.example.com/admin/*"]);
        start = start.limited(&speedwave_browser_policy::OrganizationLimits {
            max_level: BrowserLevel::Browse,
            ..Default::default()
        });
        let b = browsing(tmp.path(), start, false);
        let (mut rx, _) = browse_link(&b.channel, Level::Browse);
        let result = b
            .channel
            .call(&demo(), "readPage", &json!({"tabRef": "t1"}))
            .await;
        assert_eq!(result["isError"], true);
        assert!(text(&result).contains("sensitive pages"));
        assert!(!drain(&mut rx).contains(&"op.call".to_string()));
        assert!(audit(tmp.path(), "demo").contains("\"outcome\":\"UPDATE_EXTENSION\""));
    }

    #[tokio::test]
    async fn a_careful_click_asks_in_chrome_after_the_preparation_and_commits_once_on_allow_once() {
        let tmp = tempfile::tempdir().unwrap();
        let mut a = acting(
            tmp.path(),
            act_policy(ConsentMode::Careful, false, &[]),
            script(ActionKind::Interact),
        );
        let call = a.call("click", click_args());
        let request = a.requests.recv().await.unwrap();
        assert_eq!(a.seen(), ["op.prepare", "consent.request"]);
        assert!(request.task_allowed);
        assert_eq!(request.prepare_id, a.prepares.lock().unwrap()[0].prepare_id);
        a.answer(&request, ConsentAnswer::Once);
        let result = call.await.unwrap();
        assert_eq!(
            result["structuredContent"],
            json!({"tabRef": "t1", "origin": ACT_SITE, "effect": "none"})
        );
        assert_eq!(a.count("op.commit"), 1);
        assert_eq!(a.asked.load(std::sync::atomic::Ordering::SeqCst), 1);
        let lines = audit(tmp.path(), "demo");
        let pending = lines
            .lines()
            .find(|l| l.contains("\"kind\":\"consent.pending\""))
            .unwrap();
        assert!(!pending.contains("origin"), "{pending}");
        let decided = lines
            .lines()
            .position(|l| l.contains("\"kind\":\"action.decided\""))
            .unwrap();
        let call_line = lines
            .lines()
            .position(|l| l.contains("\"kind\":\"tool.call\""))
            .unwrap();
        assert!(decided < call_line);
        assert!(lines.contains("\"decision\":\"once\""));
        assert!(lines.contains(&format!("\"consent\":\"{}\"", request.consent_id.as_str())));

        let again = a.call("click", click_args());
        let second = a.requests.recv().await.unwrap();
        assert_ne!(
            second.consent_id, request.consent_id,
            "once covers one commit"
        );
        a.answer(&second, ConsentAnswer::Deny);
        let denied = again.await.unwrap();
        assert_eq!(text(&denied), refusal(ErrorCode::UserDenied));
        assert_eq!(a.count("op.commit"), 1);
        assert!(a.count("op.cancel") >= 1);
        assert!(audit(tmp.path(), "demo").contains("\"decision\":\"denied\""));
    }

    #[tokio::test]
    async fn an_unanswered_request_returns_consent_pending_and_the_retry_meets_it() {
        let tmp = tempfile::tempdir().unwrap();
        let mut a = acting(
            tmp.path(),
            act_policy(ConsentMode::Careful, false, &[]),
            script(ActionKind::Interact),
        );
        let first = a.call("click", click_args());
        let request = a.requests.recv().await.unwrap();
        let pending = first.await.unwrap();
        assert_eq!(text(&pending), text(&error_result(&action_pending())));
        assert_eq!(a.count("op.cancel"), 0, "the request stays open");

        let retry = a.call("click", click_args());
        let again = a.requests.recv().await.unwrap();
        assert_eq!(again.consent_id, request.consent_id, "the same request");
        assert_ne!(again.prepare_id, request.prepare_id);
        assert_eq!(a.count("op.cancel"), 1, "the first preparation is dropped");
        a.answer(&again, ConsentAnswer::Once);
        let done = retry.await.unwrap();
        assert_eq!(done["structuredContent"]["effect"], "none");
        assert_eq!(a.count("op.commit"), 1);
        assert_eq!(a.asked.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert!(
            audit(tmp.path(), "demo").contains(&format!(
                "\"consent\":\"{}\",\"decision\":\"once\"",
                request.consent_id.as_str()
            )),
            "the retry journals the consent that allowed it"
        );
    }

    fn ask_act_policy(rules: &[&str]) -> ProjectPolicy {
        ProjectPolicy::new(
            &BrowserSettings {
                level: BrowserLevel::Act,
                sites: SitesMode::Ask,
                allowlist: rules
                    .iter()
                    .map(|site| SiteRule {
                        site: (*site).into(),
                        build_urls: false,
                        trusted: false,
                        work_from_screenshots: false,
                    })
                    .collect(),
                consent: ConsentMode::Relaxed,
                ..BrowserSettings::default()
            },
            false,
        )
    }

    async fn frame_sent(a: &Acting, frame: &str) {
        while a.count(frame) == 0 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    #[tokio::test]
    async fn in_ask_mode_an_action_on_a_tab_off_the_list_asks_about_its_site_and_runs_after_the_approval(
    ) {
        let tmp = tempfile::tempdir().unwrap();
        let a = acting(
            tmp.path(),
            ask_act_policy(&[]),
            script(ActionKind::Interact),
        );
        let call = a.call("click", click_args());
        frame_sent(&a, "site.request").await;
        assert_eq!(a.count("op.commit"), 0);
        assert_eq!(a.asked.load(std::sync::atomic::Ordering::SeqCst), 1);
        *a.policy.lock().unwrap() = ask_act_policy(&[ACT_SITE]);
        a.channel
            .event(&pairing(1), Some(&a.session), site_approval(ACT_SITE));
        let result = call.await.unwrap();
        assert!(result.get("isError").is_none(), "{result}");
        assert_eq!(result["structuredContent"]["effect"], "none");
        assert_eq!(a.count("site.request"), 1);
        assert_eq!(a.count("op.commit"), 1);
        assert_eq!(a.asked.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn in_ask_mode_a_site_denied_in_chrome_ends_the_action_with_consent_denied() {
        let tmp = tempfile::tempdir().unwrap();
        let a = acting(
            tmp.path(),
            ask_act_policy(&[]),
            script(ActionKind::Interact),
        );
        let call = a.call("click", click_args());
        frame_sent(&a, "site.request").await;
        a.channel.event(
            &pairing(1),
            Some(&a.session),
            EventBody {
                kind: EventKind::SiteDenied,
                ..site_approval(ACT_SITE)
            },
        );
        let started = Instant::now();
        assert_eq!(
            text(&call.await.unwrap()),
            refusal(ErrorCode::ConsentDenied)
        );
        assert!(started.elapsed() < Duration::from_secs(1));
        let again = a.call("click", click_args()).await.unwrap();
        assert_eq!(text(&again), refusal(ErrorCode::ConsentDenied));
        assert_eq!(a.count("site.request"), 1);
        assert_eq!(a.count("op.commit"), 0);
    }

    #[tokio::test]
    async fn in_list_mode_an_action_on_a_tab_off_the_list_is_refused_with_the_list_mode_text() {
        let tmp = tempfile::tempdir().unwrap();
        let list = ProjectPolicy::new(
            &BrowserSettings {
                level: BrowserLevel::Act,
                sites: SitesMode::List,
                allowlist: vec![SiteRule {
                    site: "https://other.example.com".into(),
                    build_urls: false,
                    trusted: false,
                    work_from_screenshots: false,
                }],
                consent: ConsentMode::Relaxed,
                ..BrowserSettings::default()
            },
            false,
        );
        let a = acting(tmp.path(), list, script(ActionKind::Interact));
        let result = a.call("click", click_args()).await.unwrap();
        assert!(text(&result).contains("list mode"), "{result}");
        assert_eq!(a.count("site.request"), 0);
        assert_eq!(a.count("op.commit"), 0);
    }

    #[tokio::test]
    async fn a_prepare_without_a_report_is_cancelled_in_the_extension() {
        let tmp = tempfile::tempdir().unwrap();
        let a = acting(
            tmp.path(),
            act_policy(ConsentMode::Relaxed, false, &[]),
            Script {
                silent_prepare: true,
                ..script(ActionKind::Interact)
            },
        );
        let result = a.call("click", click_args()).await.unwrap();
        assert_eq!(text(&result), refusal(ErrorCode::Timeout));
        for _ in 0..100 {
            if a.count("op.cancel") > 0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(a.count("op.cancel"), 1);
        assert_eq!(a.count("op.commit"), 0);
    }

    #[tokio::test]
    async fn a_commit_without_a_result_says_the_action_may_have_run() {
        let tmp = tempfile::tempdir().unwrap();
        let a = acting(
            tmp.path(),
            act_policy(ConsentMode::Relaxed, false, &[]),
            Script {
                silent_commit: true,
                ..script(ActionKind::Interact)
            },
        );
        let result = a.call("click", click_args()).await.unwrap();
        assert_eq!(text(&result), text(&error_result(&action_unconfirmed())));
        assert_eq!(a.count("op.commit"), 1, "never sent again");
    }

    #[tokio::test]
    async fn a_stop_or_a_lower_level_after_the_decision_keeps_the_commit_back() {
        let tmp = tempfile::tempdir().unwrap();
        let a = acting(
            tmp.path(),
            act_policy(ConsentMode::Careful, false, &[]),
            script(ActionKind::Interact),
        );
        assert_eq!(a.channel.still_acting("demo", &a.session), Ok(()));
        *a.policy.lock().unwrap() = browse(&[ACT_SITE]);
        a.channel.refresh_policies();
        assert_eq!(
            a.channel.still_acting("demo", &a.session),
            Err(ErrorCode::Cancelled)
        );
        *a.policy.lock().unwrap() = act_policy(ConsentMode::Careful, false, &[]);
        a.channel.refresh_policies();
        a.channel.stop_session(&pairing(1)).unwrap();
        assert_eq!(
            a.channel.still_acting("demo", &a.session),
            Err(ErrorCode::StoppedByUser)
        );
    }

    #[tokio::test]
    async fn a_relaxed_click_and_a_trusted_site_commit_without_asking() {
        let tmp = tempfile::tempdir().unwrap();
        let a = acting(
            tmp.path(),
            act_policy(ConsentMode::Relaxed, false, &[]),
            script(ActionKind::Interact),
        );
        let result = a.call("click", click_args()).await.unwrap();
        assert_eq!(result["structuredContent"]["effect"], "none");
        assert_eq!(a.seen(), ["op.prepare", "op.commit"]);
        assert!(audit(tmp.path(), "demo").contains("\"decision\":\"relaxed\""));

        let tmp = tempfile::tempdir().unwrap();
        let a = acting(
            tmp.path(),
            act_policy(ConsentMode::Careful, true, &[]),
            script(ActionKind::Input),
        );
        let typed = a
            .call(
                "type",
                json!({"tabRef": "t1", "ref": "e40", "text": "Gotowe, PR #12"}),
            )
            .await
            .unwrap();
        assert_eq!(typed["structuredContent"]["length"], 14);
        let lines = audit(tmp.path(), "demo");
        assert!(lines.contains("\"decision\":\"trusted\""));
        assert!(lines.contains("\"text_length\":14"));
        assert!(!lines.contains("Gotowe"), "no typed value in the journal");
    }

    #[tokio::test]
    async fn a_frame_read_from_another_origin_makes_typing_on_a_trusted_site_ask() {
        let tmp = tempfile::tempdir().unwrap();
        let mut a = acting(
            tmp.path(),
            act_policy(ConsentMode::Careful, true, &[]),
            script(ActionKind::Input),
        );
        a.channel
            .read_frames("demo", &[Origin::new("https://other.example").unwrap()]);
        let call = a.call("type", json!({"tabRef": "t1", "ref": "e40", "text": "x"}));
        let request = a.requests.recv().await.unwrap();
        a.answer(&request, ConsentAnswer::Deny);
        assert_eq!(text(&call.await.unwrap()), refusal(ErrorCode::UserDenied));
    }

    #[tokio::test]
    async fn a_frame_seen_on_a_screenshot_makes_typing_on_a_trusted_site_ask() {
        let tmp = tempfile::tempdir().unwrap();
        let mut a = acting(
            tmp.path(),
            act_policy(ConsentMode::Careful, true, &[]),
            Script {
                call_output: Some(OpOutput::Screenshot(ScreenshotOutput {
                    tab: TabRef::new("t1").unwrap(),
                    origin: Origin::new(ACT_SITE).unwrap(),
                    image: JpegImage::new("_9j_2w").unwrap(),
                    width: 4,
                    height: 2,
                    masked: 0,
                    frame_origins: vec![Origin::new("https://other.example").unwrap()],
                })),
                ..script(ActionKind::Input)
            },
        );
        let shot = a
            .channel
            .call(
                &caller("demo", ScreenshotAccess::Enabled),
                "screenshot",
                &json!({"tabRef": "t1"}),
            )
            .await;
        assert!(shot.get("isError").is_none(), "{shot}");
        let call = a.call("type", json!({"tabRef": "t1", "ref": "e40", "text": "x"}));
        let request = tokio::time::timeout(Duration::from_secs(5), a.requests.recv())
            .await
            .unwrap()
            .unwrap();
        a.answer(&request, ConsentAnswer::Deny);
        assert_eq!(text(&call.await.unwrap()), refusal(ErrorCode::UserDenied));
    }

    #[tokio::test]
    async fn a_preparation_answered_under_another_id_is_cancelled_under_its_own() {
        let tmp = tempfile::tempdir().unwrap();
        let a = acting(
            tmp.path(),
            act_policy(ConsentMode::Careful, false, &[]),
            Script {
                reply_id: Some(PrepareId::new("p-other").unwrap()),
                ..script(ActionKind::Interact)
            },
        );
        let result = a.call("click", click_args()).await.unwrap();
        assert_eq!(text(&result), refusal(ErrorCode::Internal));
        assert_eq!(a.seen(), ["op.prepare", "op.cancel"]);
        let sent = a.prepares.lock().unwrap()[0].prepare_id.clone();
        assert_eq!(*a.cancelled.lock().unwrap(), [sent]);
    }

    #[tokio::test]
    async fn a_user_step_is_refused_without_a_request() {
        let tmp = tempfile::tempdir().unwrap();
        let a = acting(
            tmp.path(),
            act_policy(ConsentMode::Careful, false, &[]),
            Script {
                user_step: Some(UserStep::Password),
                ..script(ActionKind::Input)
            },
        );
        let result = a
            .call("type", json!({"tabRef": "t1", "ref": "e40", "text": "x"}))
            .await
            .unwrap();
        assert_eq!(
            text(&result),
            text(&error_result(&user_step_denial(UserStep::Password)))
        );
        assert_eq!(a.seen(), ["op.prepare", "op.cancel"]);
        assert!(audit(tmp.path(), "demo").contains("\"decision\":\"user_step\""));
    }

    #[tokio::test]
    async fn a_user_step_from_a_field_names_the_field() {
        let tmp = tempfile::tempdir().unwrap();
        let a = acting(
            tmp.path(),
            act_policy(ConsentMode::Careful, false, &[]),
            Script {
                user_step: Some(UserStep::Password),
                step_field: Some("Current password".into()),
                ..script(ActionKind::Input)
            },
        );
        let result = a
            .call("type", json!({"tabRef": "t1", "ref": "e40", "text": "x"}))
            .await
            .unwrap();
        let message = text(&result);
        assert!(
            message.starts_with(
                "Error: This step is the user's: the page has a field that looks like a password, named"
            ),
            "{message}"
        );
        assert!(message.contains("Current password"), "{message}");
        assert!(!message.contains("signing in"), "{message}");
        assert_eq!(a.seen(), ["op.prepare", "op.cancel"]);
    }

    #[tokio::test]
    async fn a_stop_from_desktop_ends_the_waiting_request_and_halts_the_extension() {
        let tmp = tempfile::tempdir().unwrap();
        let mut a = acting(
            tmp.path(),
            act_policy(ConsentMode::Careful, false, &[]),
            script(ActionKind::Interact),
        );
        let call = a.call("click", click_args());
        a.requests.recv().await.unwrap();
        a.channel.stop_session(&pairing(1)).unwrap();
        assert_eq!(
            text(&call.await.unwrap()),
            refusal(ErrorCode::StoppedByUser)
        );
        let seen = a.seen();
        assert!(seen.contains(&"session.stop".to_string()));
        assert!(seen.contains(&"op.cancel".to_string()));
        assert!(sessions(&a.channel)[0].3, "stopped");
        assert!(audit(tmp.path(), "demo").contains("\"kind\":\"session.stopped\""));
        a.channel.event(
            &pairing(1),
            Some(&a.session),
            EventBody {
                kind: EventKind::Stop,
                tab: None,
                origin: None,
                title: None,
                blocker: None,
            },
        );
        assert_eq!(
            audit(tmp.path(), "demo")
                .matches("\"kind\":\"session.stopped\"")
                .count(),
            1,
            "the extension's echo is not journaled again"
        );
        let refused = a.call("click", click_args()).await.unwrap();
        assert_eq!(text(&refused), refusal(ErrorCode::StoppedByUser));
        assert_eq!(a.count("op.prepare"), 1, "no preparation while stopped");
    }

    #[test]
    fn a_stop_from_desktop_needs_an_act_extension() {
        let tmp = tempfile::tempdir().unwrap();
        let b = browsing(tmp.path(), browse(&["*.example.com"]), false);
        let (mut rx, _) = browse_link(&b.channel, Level::Browse);
        assert_eq!(
            b.channel.stop_session(&pairing(1)),
            Err(ErrorCode::UpdateExtension)
        );
        assert!(!drain(&mut rx).contains(&"session.stop".to_string()));
        assert_eq!(
            b.channel.stop_session(&pairing(9)),
            Err(ErrorCode::NoSession)
        );
        b.channel.detach_link(&pairing(1), 1);
        assert_eq!(
            b.channel.stop_session(&pairing(1)),
            Err(ErrorCode::BrowserNotConnected)
        );
    }

    #[tokio::test]
    async fn lowering_the_level_cancels_the_waiting_action() {
        let tmp = tempfile::tempdir().unwrap();
        let mut a = acting(
            tmp.path(),
            act_policy(ConsentMode::Careful, false, &[]),
            script(ActionKind::Interact),
        );
        let call = a.call("click", click_args());
        a.requests.recv().await.unwrap();
        *a.policy.lock().unwrap() = browse(&[ACT_SITE]);
        a.channel.refresh_policies();
        assert_eq!(text(&call.await.unwrap()), refusal(ErrorCode::Cancelled));
        assert!(a.seen().contains(&"op.cancel".to_string()));
        assert_eq!(a.count("op.commit"), 0);
    }

    #[tokio::test]
    async fn an_upload_sends_the_staged_host_path_and_reports_count_and_bytes() {
        let tmp = tempfile::tempdir().unwrap();
        let mut a = acting(
            tmp.path(),
            act_policy(ConsentMode::Careful, false, &[]),
            script(ActionKind::Upload),
        );
        let call = a.call(
            "upload",
            json!({"tabRef": "t1", "ref": "e50", "files": ["docs/raport.pdf"]}),
        );
        let request = a.requests.recv().await.unwrap();
        let prepared = a.prepares.lock().unwrap()[0].clone();
        let staged_path = match prepared.action {
            speedwave_browser_protocol::ActionArgs::Upload(upload) => upload.files[0].path.clone(),
            other => panic!("expected an upload, got {other:?}"),
        };
        assert!(staged_path.ends_with("docs_raport.pdf"));
        assert!(
            !std::path::Path::new(&staged_path).exists(),
            "nothing is copied while the person decides"
        );
        a.answer(&request, ConsentAnswer::Once);
        let result = call.await.unwrap();
        assert_eq!(
            result["structuredContent"],
            json!({"tabRef": "t1", "count": 1, "bytes": 52_311})
        );
        let lines = audit(tmp.path(), "demo");
        assert!(lines.contains("\"files\":1,\"bytes\":52311"));
        assert!(!lines.contains("raport"), "no file name in the journal");
        assert_eq!(
            std::fs::read(&staged_path).unwrap().len(),
            52_311,
            "the checked content is copied right before the commit"
        );

        let refused = a
            .call(
                "upload",
                json!({"tabRef": "t1", "ref": "e50", "files": ["big.bin"]}),
            )
            .await
            .unwrap();
        assert_eq!(
            text(&refused),
            text(&error_result(&UploadRefusal::TooLarge.denial("big.bin")))
        );
        let outside = a
            .call(
                "upload",
                json!({"tabRef": "t1", "ref": "e50", "files": ["../poza.txt"]}),
            )
            .await
            .unwrap();
        assert_eq!(outside["isError"], true);
        assert_eq!(
            a.count("op.prepare"),
            1,
            "no preparation for a refused file"
        );
        assert_eq!(
            *a.staged.lock().unwrap(),
            ["docs/raport.pdf", "big.bin"],
            "a path refused before the disk is never staged"
        );
        a.channel.end_session(&pairing(1));
        assert!(
            !std::path::Path::new(&staged_path).exists(),
            "the copies go with the session"
        );
    }

    #[tokio::test]
    async fn a_navigation_that_meets_a_leave_page_dialog_returns_the_dialog() {
        let tmp = tempfile::tempdir().unwrap();
        let a = acting(
            tmp.path(),
            act_policy(ConsentMode::Careful, false, &[]),
            Script {
                output: Some(OpOutput::Action(ActionOutput {
                    tab: TabRef::new("t1").unwrap(),
                    origin: Origin::new(ACT_SITE).unwrap(),
                    effect: ActionEffect::Dialog,
                    selected: None,
                    dialog: Some(speedwave_browser_protocol::DialogKind::BeforeUnload),
                    target: None,
                    length_before: None,
                    length_after: None,
                    frame_origin: None,
                    control: None,
                })),
                ..script(ActionKind::Navigate)
            },
        );
        let result = a
            .call("navigate", json!({"tabRef": "t1", "linkRef": "e12"}))
            .await
            .unwrap();
        assert_eq!(
            result["structuredContent"],
            json!({"tabRef": "t1", "origin": ACT_SITE, "effect": "dialog", "dialog": "beforeunload"})
        );
        assert_eq!(a.seen(), ["op.prepare", "op.commit"]);
    }

    #[tokio::test]
    async fn a_read_page_keeps_the_prepared_action_and_a_scroll_drops_it() {
        let tmp = tempfile::tempdir().unwrap();
        let mut a = acting(
            tmp.path(),
            act_policy(ConsentMode::Careful, false, &[]),
            script(ActionKind::Interact),
        );
        let call = a.call("click", click_args());
        let request = a.requests.recv().await.unwrap();
        a.call("scroll", json!({"tabRef": "t1", "direction": "down"}))
            .await
            .unwrap();
        assert_eq!(text(&call.await.unwrap()), refusal(ErrorCode::Cancelled));
        a.answer(&request, ConsentAnswer::Once);
        assert_eq!(a.count("op.commit"), 0);
    }
}

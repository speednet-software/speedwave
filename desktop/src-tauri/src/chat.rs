use crate::chat_chunk::emit_chunk;
use crate::claude_history;
use crate::notifications::{notify_session_event, SessionEvent as Notification};
use crate::pii_display::DisplayPolicy;
use crate::session_info::{
    session_info_state_from, ModelSwitchFailedEvent, SessionInfoEvent, SessionInfoState,
    MODEL_SWITCH_FAILED_EVENT, SESSION_INFO_EVENT,
};
use speedwave_runtime::api::chat_history::{ChatHistory, Recorder, ResumeFrom, SessionStart};
use speedwave_runtime::api::harness_session::{
    self, CheckedStart, ControlError, HarnessSession, InstanceSlot, SessionEnd, SessionEvent,
    SessionEvents, SessionInfo, SessionLog, SessionRequest, StreamEvent, WireContentBlock,
    MODEL_SETTLE_WAIT,
};
use speedwave_runtime::api::llm_selection::ConversationPair;
use speedwave_runtime::api::{config, consts, runtime};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager};

pub(crate) const MAX_MESSAGE_LEN: usize = 1_000_000;

pub(crate) const FIRST_TURN_WAIT: Duration = MODEL_SETTLE_WAIT;

const SESSION_LOG_LIMIT: u64 = 2 * 1024 * 1024;

#[derive(Clone)]
pub(crate) struct FirstTurnGate(Arc<(Mutex<bool>, std::sync::Condvar)>);

impl FirstTurnGate {
    fn open() -> Self {
        Self(Arc::new((Mutex::new(true), std::sync::Condvar::new())))
    }

    fn closed() -> Self {
        Self(Arc::new((Mutex::new(false), std::sync::Condvar::new())))
    }

    pub(crate) fn release(&self) {
        let (open, changed) = &*self.0;
        *open.lock().unwrap_or_else(PoisonError::into_inner) = true;
        changed.notify_all();
    }

    pub(crate) fn is(&self, other: &FirstTurnGate) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    pub(crate) fn wait(&self, limit: Duration) -> bool {
        let (open, changed) = &*self.0;
        let guard = open.lock().unwrap_or_else(PoisonError::into_inner);
        let (guard, _) = changed
            .wait_timeout_while(guard, limit, |open| !*open)
            .unwrap_or_else(PoisonError::into_inner);
        *guard
    }
}

type SessionInfoEmitter = Arc<dyn Fn(SessionInfoState) + Send + Sync>;

#[derive(Clone, Default)]
struct TurnHold(Arc<Mutex<Option<crate::keep_awake::Hold>>>);

struct Reader {
    app: AppHandle,
    project: String,
    tab_id: String,
    transcript: Arc<Mutex<Option<String>>>,
    session: HarnessSession,
    hold: TurnHold,
    stopping: Arc<AtomicBool>,
    info: Arc<Mutex<SessionInfoState>>,
    info_emitter: Option<SessionInfoEmitter>,
    title: Arc<crate::session_title::TitleState>,
    policy: DisplayPolicy,
    recorder: Option<Recorder>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct RanOn {
    transcript: Option<String>,
    pair: ConversationPair,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum TabPair {
    Running {
        session_id: Option<String>,
        pair: ConversationPair,
    },
    Ended {
        session_id: String,
        pair: ConversationPair,
    },
}

impl RanOn {
    pub(crate) fn conversation(&self, session_id: &str) -> Option<ConversationPair> {
        self.transcript
            .as_deref()
            .filter(|transcript| *transcript == session_id)
            .map(|_| self.pair.clone())
    }

    pub(crate) fn into_pair(self) -> ConversationPair {
        self.pair
    }
}

pub struct ChatSession {
    project_name: String,
    tab_id: String,
    pub(crate) transcript: Arc<Mutex<Option<String>>>,
    session: Option<HarnessSession>,
    session_info: Arc<Mutex<SessionInfoState>>,
    session_info_emitter: Option<SessionInfoEmitter>,
    drain_handles: Vec<std::thread::JoinHandle<()>>,
    session_log_path: Option<std::path::PathBuf>,
    instance: InstanceSlot,
    stopping: Arc<AtomicBool>,
    turn_hold: TurnHold,
    first_turn_gate: FirstTurnGate,
    title_state: Arc<crate::session_title::TitleState>,
    recorder: Option<Recorder>,
    ran_on: Option<RanOn>,
}

impl ChatSession {
    pub fn new(project_name: &str, tab_id: &str, transcript: Arc<Mutex<Option<String>>>) -> Self {
        let title_state =
            crate::session_title::TitleState::new(project_name, tab_id, Arc::clone(&transcript));
        Self {
            project_name: project_name.to_string(),
            tab_id: tab_id.to_string(),
            transcript,
            session: None,
            session_info: Arc::new(Mutex::new(SessionInfoState::Unavailable)),
            session_info_emitter: None,
            drain_handles: Vec::new(),
            session_log_path: None,
            instance: InstanceSlot::default(),
            stopping: Arc::new(AtomicBool::new(false)),
            turn_hold: TurnHold::default(),
            first_turn_gate: FirstTurnGate::open(),
            title_state,
            recorder: None,
            ran_on: None,
        }
    }

    pub(crate) fn after(mut self, ran_on: Option<RanOn>) -> Self {
        self.ran_on = ran_on;
        self
    }

    pub(crate) fn ran_on(&self) -> Option<RanOn> {
        match &self.session {
            Some(session) => Some(RanOn {
                transcript: self
                    .transcript
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .clone(),
                pair: session.running_on().pair,
            }),
            None => self.ran_on.clone(),
        }
    }

    pub(crate) fn tab_pair(&self) -> Option<TabPair> {
        let runs = self
            .session
            .as_ref()
            .is_some_and(HarnessSession::is_running);
        let RanOn { transcript, pair } = self.ran_on()?;
        match transcript {
            session_id if runs => Some(TabPair::Running { session_id, pair }),
            Some(session_id) => Some(TabPair::Ended { session_id, pair }),
            None => None,
        }
    }

    pub(crate) fn provider_kind(&self) -> Option<config::LlmProviderKind> {
        let session = self.session.as_ref();
        session.map(|session| session.running_on().kind)
    }

    pub(crate) fn sharing_instance(mut self, slot: InstanceSlot) -> Self {
        self.instance = slot;
        self
    }

    pub(crate) fn instance_handle(&self) -> InstanceSlot {
        self.instance.clone()
    }

    pub(crate) fn first_turn_gate(&self) -> FirstTurnGate {
        self.first_turn_gate.clone()
    }

    pub(crate) fn session_info_state(&self) -> SessionInfoState {
        self.session_info
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    pub fn start(
        &mut self,
        app_handle: AppHandle,
        checked: CheckedStart,
        allow_log_truncate: bool,
    ) -> anyhow::Result<ConversationPair> {
        let rt = runtime::detect_runtime();
        let history = self.open_history();
        let continues = checked.continues().map(str::to_string);
        let at_message = checked.at_message().map(str::to_string);
        let resume_session_id = continues.as_deref();

        self.stop_running_session();
        self.stopping = Arc::new(AtomicBool::new(false));
        let session_log_path = self.open_session_log(allow_log_truncate);
        #[cfg(feature = "e2e")]
        let launch_args = crate::e2e_support::claude_debug_args();
        #[cfg(not(feature = "e2e"))]
        let launch_args = Vec::new();

        let request = SessionRequest {
            resume_snapshot: resume_session_id.and_then(|id| self.resume_snapshot(id)),
            launch_args,
            log: speedwave_runtime::api::log_file::open_log_file(&session_log_path)
                .map(|file| SessionLog::new(file, &self.tab_id)),
            instance: self.instance.clone(),
        };
        let (session, events) = harness_session::open(&rt, checked, request)?;
        let started_on = session.running_on();
        let asks_for_session_info = started_on.kind.is_anthropic();

        *self
            .transcript
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = resume_session_id.map(str::to_string);
        self.first_turn_gate = gate_following(&session);
        self.session_info = Arc::new(Mutex::new(if asks_for_session_info {
            SessionInfoState::Pending
        } else {
            SessionInfoState::Unavailable
        }));
        #[cfg(feature = "e2e")]
        {
            crate::e2e_support::record_spawn_args(
                &self.tab_id,
                &crate::e2e_support::launch_args(session.launch_model(), session.launch_effort()),
            );
            crate::e2e_support::record_spawn_started(&self.tab_id, asks_for_session_info);
        }
        self.session_info_emitter = asks_for_session_info.then(|| {
            let app = app_handle.clone();
            let project = self.project_name.clone();
            let tab_id = self.tab_id.clone();
            let emit: SessionInfoEmitter = Arc::new(move |status: SessionInfoState| {
                emit_session_info(&app, &project, &tab_id, status)
            });
            emit
        });

        self.recorder = history.map(|history| {
            history.begin_session(
                SessionStart {
                    pair: started_on.pair.clone(),
                    resume: resume_session_id.map(|id| ResumeFrom {
                        session_id: id.to_string(),
                        at_message,
                        title: claude_history::read_session_title(&self.project_name, id)
                            .ok()
                            .flatten(),
                    }),
                },
                Box::new(session.clone()),
            )
        });
        self.title_state
            .restart(app_handle.clone(), self.recorder.clone());
        if let Some(id) = resume_session_id {
            self.title_state.refresh(id);
        }

        let reader = Reader {
            app: app_handle,
            project: self.project_name.clone(),
            tab_id: self.tab_id.clone(),
            transcript: self.transcript.clone(),
            session: session.clone(),
            hold: self.turn_hold.clone(),
            stopping: self.stopping.clone(),
            info: self.session_info.clone(),
            info_emitter: self.session_info_emitter.clone(),
            title: self.title_state.clone(),
            policy: crate::pii_display::load_display_policy(consts::data_dir(), &self.project_name),
            recorder: self.recorder.clone(),
        };
        self.drain_handles
            .push(std::thread::spawn(move || reader.run(events)));

        if let Some(emit) = self.session_info_emitter.clone() {
            self.spawn_session_info_probe(&session, started_on.kind, emit);
        }

        crate::history_import::spawn(&self.project_name, session.clone(), self.stopping.clone());

        self.session_log_path = Some(session_log_path);
        self.session = Some(session);
        Ok(started_on.pair)
    }

    pub fn send_message(&self, blocks: &[WireContentBlock]) -> anyhow::Result<()> {
        let session = self.harness()?;
        let joined: String = blocks
            .iter()
            .map(|WireContentBlock::Text { text }| text.as_str())
            .collect();
        self.turn_hold.hold();
        if let Some(recorder) = &self.recorder {
            recorder.record_user_message(&joined);
        }
        let sent = session.send_message(blocks);
        if sent.is_ok() {
            self.title_state.request_for_message(&joined, &session);
        } else {
            self.turn_hold.release();
            if let Some(recorder) = &self.recorder {
                recorder.forget_last_user_message();
            }
        }
        sent.map_err(Into::into)
    }

    pub fn submit_question_answer(
        &self,
        tool_use_id: &str,
        question_idx: usize,
        answer: &str,
    ) -> anyhow::Result<()> {
        let session = self.harness()?;
        self.turn_hold.hold();
        let answered = session.answer_question(tool_use_id, question_idx, answer);
        if answered.is_err() {
            self.turn_hold.release();
        }
        answered.map_err(Into::into)
    }

    pub fn interrupt(&self) -> anyhow::Result<()> {
        self.harness()?.interrupt()?;
        Ok(())
    }

    pub(crate) fn harness(&self) -> anyhow::Result<HarnessSession> {
        self.session
            .clone()
            .ok_or_else(|| anyhow::anyhow!("no active session"))
    }

    fn open_history(&self) -> Option<ChatHistory> {
        match ChatHistory::open(consts::data_dir(), &self.project_name) {
            Ok(history) => Some(history),
            Err(e) => {
                log::warn!(
                    "the chat history of project={} is not kept: {e}",
                    self.project_name
                );
                None
            }
        }
    }

    fn stop_running_session(&mut self) {
        if self.session.is_some() {
            if let Err(e) = self.stop() {
                log::warn!("failed to stop the previous session before a start: {e}");
            }
        }
    }

    pub fn stop(&mut self) -> anyhow::Result<()> {
        self.stopping.store(true, Ordering::SeqCst);
        self.ran_on = self.ran_on();
        let session = self.session.take();
        if let Some(session) = &session {
            session.stop();
        }
        self.turn_hold.release();
        end_session_info(&self.session_info, self.session_info_emitter.as_ref());
        self.join_threads();
        if let Some(log_path) = self.session_log_path.take() {
            let mut file = speedwave_runtime::api::log_file::open_log_file(&log_path);
            speedwave_runtime::api::log_file::write_log_line(
                &mut file,
                &speedwave_runtime::api::log_file::tab_tag(&self.tab_id, "SESSION"),
                "stopped",
            );
        }
        Ok(())
    }

    fn open_session_log(&self, allow_truncate: bool) -> std::path::PathBuf {
        let path = consts::claude_session_log_path(&self.project_name);
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if allow_truncate {
            speedwave_runtime::api::log_file::truncate_if_oversized(&path, SESSION_LOG_LIMIT);
        }
        let mut file = speedwave_runtime::api::log_file::open_log_file(&path);
        speedwave_runtime::api::log_file::write_log_line(
            &mut file,
            &speedwave_runtime::api::log_file::tab_tag(&self.tab_id, "SESSION"),
            "started",
        );
        path
    }

    fn resume_snapshot(&self, session_id: &str) -> Option<harness_session::ResumeSnapshot> {
        match claude_history::compute_resume_snapshot(&self.project_name, session_id) {
            Ok(snapshot) => Some(snapshot.for_harness()),
            Err(e) => {
                log::warn!("resume snapshot for session {session_id} unavailable: {e}");
                None
            }
        }
    }

    fn spawn_session_info_probe(
        &mut self,
        session: &HarnessSession,
        kind: config::LlmProviderKind,
        emit: SessionInfoEmitter,
    ) {
        let project = self.project_name.clone();
        let slot = self.session_info.clone();
        let stopping = self.stopping.clone();
        let session = session.clone();
        announce_pending_session_info(&slot, |status| emit(status));
        let handle = std::thread::spawn(move || {
            probe_session_info(
                || session.session_info(),
                &slot,
                &stopping,
                |status| {
                    let info = match status {
                        SessionInfoState::Ready { info } => Some(info),
                        SessionInfoState::Pending | SessionInfoState::Unavailable => None,
                    };
                    crate::model_picker::normalize_pin_for_session(
                        consts::data_dir(),
                        &project,
                        kind,
                        info,
                    );
                },
                |status| emit(status),
            );
        });
        self.drain_handles.push(handle);
    }

    fn join_threads(&mut self) {
        const READER_GRACE: Duration = Duration::from_millis(200);
        const READER_POLL: Duration = Duration::from_millis(10);
        let deadline = std::time::Instant::now() + READER_GRACE;
        for handle in self.drain_handles.drain(..) {
            while !handle.is_finished() && std::time::Instant::now() < deadline {
                std::thread::sleep(READER_POLL);
            }
            if handle.is_finished() {
                if let Err(e) = handle.join() {
                    log::warn!("reader thread panicked during stop: {e:?}");
                }
            } else {
                log::warn!(
                    "reader thread {:?} still running after {READER_GRACE:?} grace on stop, detaching",
                    handle.thread().id()
                );
            }
        }
    }
}

impl Drop for ChatSession {
    fn drop(&mut self) {
        self.stop().ok();
    }
}

impl Reader {
    fn run(self, events: SessionEvents) {
        for event in events {
            match event {
                SessionEvent::Stream(event) => self.on_stream(*event),
                SessionEvent::Switched(running) => {
                    if let Some(recorder) = &self.recorder {
                        recorder.record_pair(running.pair);
                    }
                }
                SessionEvent::ModelSwitchFailed { model, reason } => {
                    self.on_model_switch_failed(model, reason)
                }
                SessionEvent::Ended(end) => self.on_end(&end),
            }
        }
    }

    fn on_stream(&self, event: StreamEvent) {
        if self.stopping.load(Ordering::SeqCst) {
            return;
        }
        let turn_end = turn_end_notification(&event);
        let ended_in_error = turn_end == Some(Notification::SessionError);
        let result_session_id = match &event {
            StreamEvent::Result { session_id, .. } if !session_id.is_empty() => {
                Some(session_id.clone())
            }
            _ => None,
        };
        let asks_the_person = matches!(event, StreamEvent::AskUserQuestion { .. });
        if let Some(id) = transcript_id_of(&event) {
            *self
                .transcript
                .lock()
                .unwrap_or_else(PoisonError::into_inner) = Some(id.to_string());
        }
        if turn_end.is_some() {
            self.hold.release();
        }
        let recorded = self.recorder.as_ref().map(|_| event.clone());
        emit_chunk(&self.app, &self.tab_id, event, &self.policy);
        if let (Some(recorder), Some(event)) = (&self.recorder, &recorded) {
            recorder.record(event);
        }
        if asks_the_person {
            self.hold.release();
            self.notify(Notification::AwaitingInput);
        }
        if turn_end.is_some() {
            self.on_turn_end(turn_end, result_session_id.as_deref(), ended_in_error);
        }
    }

    fn on_turn_end(
        &self,
        turn_end: Option<Notification>,
        result_session_id: Option<&str>,
        ended_in_error: bool,
    ) {
        self.title
            .refresh_at_result(result_session_id, ended_in_error);
        let next_turn_started = result_session_id.is_some_and(|id| self.drain_queued_message(id));
        if let Some(notification) = unless_next_turn_started(turn_end, next_turn_started) {
            self.notify(notification);
        }
    }

    fn on_model_switch_failed(&self, model: String, reason: String) {
        if self.stopping.load(Ordering::SeqCst) {
            log::info!("the session stopped before the switch to {model} was answered");
            return;
        }
        let event = ModelSwitchFailedEvent {
            project: self.project.clone(),
            tab_id: self.tab_id.clone(),
            model,
            reason,
        };
        if let Err(e) = self.app.emit(MODEL_SWITCH_FAILED_EVENT, event) {
            log::warn!("failed to emit the model switch failure event: {e}");
        }
    }

    fn on_end(&self, end: &SessionEnd) {
        if let Some(recorder) = &self.recorder {
            recorder.finish_turn();
        }
        self.hold.release();
        end_session_info(&self.info, self.info_emitter.as_ref());
        if end.error_surfaced {
            self.notify(Notification::SessionError);
        }
    }

    fn drain_queued_message(&self, session_id: &str) -> bool {
        let queue = self
            .app
            .state::<speedwave_runtime::api::session::QueuedMessageService>();
        queue
            .take(session_id)
            .is_some_and(|drained| self.send_drained(session_id, &drained.text))
    }

    fn send_drained(&self, session_id: &str, text: &str) -> bool {
        self.hold.hold();
        let sent = self.session.send_queued_message(session_id, text);
        match &sent {
            Ok(()) => {
                self.title.request_for_message(text, &self.session);
                log::debug!("queue drained: {} bytes for session", text.len());
            }
            Err(e) => {
                log::warn!("failed to send the queued message: {e}");
                self.hold.release();
            }
        }
        sent.is_ok()
    }

    fn notify(&self, event: Notification) {
        notify_session_event(&self.app, &self.project, &self.tab_id, event);
    }
}

impl TurnHold {
    fn hold(&self) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get_or_insert_with(|| crate::keep_awake::hold("a chat turn"));
    }

    fn release(&self) {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).take();
    }
}

fn gate_following(session: &HarnessSession) -> FirstTurnGate {
    if session.wait_until_settled(Duration::ZERO) {
        return FirstTurnGate::open();
    }
    let gate = FirstTurnGate::closed();
    let follower = session.clone();
    let released = gate.clone();
    std::thread::spawn(move || {
        follower.wait_until_settled(FIRST_TURN_WAIT);
        released.release();
    });
    gate
}

fn emit_session_info(
    app_handle: &AppHandle,
    project: &str,
    tab_id: &str,
    status: SessionInfoState,
) {
    let event = SessionInfoEvent {
        project: project.to_string(),
        tab_id: tab_id.to_string(),
        status,
    };
    if let Err(e) = app_handle.emit(SESSION_INFO_EVENT, event) {
        log::warn!("failed to emit the chat session info event: {e}");
    }
}

fn probe_session_info(
    query: impl FnOnce() -> Result<SessionInfo, ControlError>,
    slot: &Mutex<SessionInfoState>,
    stopping: &AtomicBool,
    prepare: impl FnOnce(&SessionInfoState),
    emit: impl FnOnce(SessionInfoState),
) -> Option<SessionInfoState> {
    let status = session_info_state_from(query());
    let mut reported = None;
    if !stopping.load(Ordering::SeqCst) {
        prepare(&status);
        let mut slot = slot.lock().unwrap_or_else(PoisonError::into_inner);
        if !stopping.load(Ordering::SeqCst) && *slot == SessionInfoState::Pending {
            *slot = status.clone();
            emit(status.clone());
            reported = Some(status);
        }
    }
    reported
}

fn announce_pending_session_info(
    slot: &Mutex<SessionInfoState>,
    emit: impl FnOnce(SessionInfoState),
) {
    let slot = slot.lock().unwrap_or_else(PoisonError::into_inner);
    if *slot == SessionInfoState::Pending {
        emit(SessionInfoState::Pending);
    }
}

fn end_session_info(slot: &Mutex<SessionInfoState>, emit: Option<&SessionInfoEmitter>) {
    let mut slot = slot.lock().unwrap_or_else(PoisonError::into_inner);
    let reported = *slot != SessionInfoState::Unavailable;
    *slot = SessionInfoState::Unavailable;
    if let Some(emit) = emit.filter(|_| reported) {
        emit(SessionInfoState::Unavailable);
    }
}

fn turn_end_notification(event: &StreamEvent) -> Option<Notification> {
    match event {
        StreamEvent::Result { .. } => Some(Notification::TurnFinished),
        StreamEvent::Error {
            turn_ended: true, ..
        } => Some(Notification::SessionError),
        _ => None,
    }
}

fn transcript_id_of(event: &StreamEvent) -> Option<&str> {
    match event {
        StreamEvent::SystemInit {
            session_id: Some(id),
            ..
        } => Some(id),
        StreamEvent::Result { session_id, .. } if !session_id.is_empty() => Some(session_id),
        _ => None,
    }
}

fn unless_next_turn_started(
    event: Option<Notification>,
    next_turn_started: bool,
) -> Option<Notification> {
    event.filter(|e| !(next_turn_started && *e == Notification::TurnFinished))
}

#[cfg(test)]
pub(crate) mod test_support {
    use super::*;

    impl RanOn {
        pub(crate) fn for_test(transcript: Option<&str>, pair: ConversationPair) -> Self {
            Self {
                transcript: transcript.map(str::to_string),
                pair,
            }
        }
    }

    impl ChatSession {
        pub(crate) fn hold_first_turn(&mut self) -> FirstTurnGate {
            self.first_turn_gate = FirstTurnGate::closed();
            self.first_turn_gate.clone()
        }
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
    use crate::session_usage::test_support::fixture;
    use serde::Deserialize;

    fn initialize_info() -> SessionInfo {
        SessionInfo::deserialize(&fixture()["run_A"]["initialize"]).unwrap()
    }

    #[test]
    fn probe_session_info_stores_the_parsed_initialize_result() {
        let slot = Mutex::new(SessionInfoState::Pending);
        let stopping = std::sync::atomic::AtomicBool::new(false);
        let mut reported = None;
        let status = probe_session_info(
            || Ok(initialize_info()),
            &slot,
            &stopping,
            |_| {},
            |status| reported = Some(status),
        )
        .expect("a live session reports its status");
        assert!(matches!(&status, SessionInfoState::Ready { info } if info.models.len() == 6));
        assert_eq!(*slot.lock().unwrap(), status);
        assert_eq!(reported, Some(status));
    }

    #[test]
    fn probe_session_info_degrades_to_unavailable_when_the_request_fails() {
        let slot = Mutex::new(SessionInfoState::Pending);
        let stopping = std::sync::atomic::AtomicBool::new(false);
        let status = probe_session_info(
            || {
                Err(ControlError::Timeout {
                    subtype: "initialize".to_string(),
                    timeout: std::time::Duration::from_secs(15),
                })
            },
            &slot,
            &stopping,
            |_| {},
            |_| {},
        );
        assert_eq!(status, Some(SessionInfoState::Unavailable));
        assert_eq!(*slot.lock().unwrap(), SessionInfoState::Unavailable);
    }

    #[test]
    fn probe_session_info_of_a_stopped_session_reports_nothing() {
        let slot = Mutex::new(SessionInfoState::Unavailable);
        let stopping = std::sync::atomic::AtomicBool::new(true);
        let mut prepared = false;
        let mut reported = false;
        let status = probe_session_info(
            || Err(ControlError::SessionEnded),
            &slot,
            &stopping,
            |_| prepared = true,
            |_| reported = true,
        );
        assert_eq!(status, None);
        assert!(!prepared);
        assert!(!reported);
        assert_eq!(*slot.lock().unwrap(), SessionInfoState::Unavailable);
    }

    #[test]
    fn the_probe_prepares_its_report_without_holding_the_info_lock() {
        let slot = Mutex::new(SessionInfoState::Pending);
        let stopping = std::sync::atomic::AtomicBool::new(false);
        let mut free_while_preparing = false;
        let mut locked_while_emitting = false;
        let status = probe_session_info(
            || Ok(initialize_info()),
            &slot,
            &stopping,
            |_| free_while_preparing = slot.try_lock().is_ok(),
            |_| locked_while_emitting = slot.try_lock().is_err(),
        );
        assert!(status.is_some());
        assert!(free_while_preparing);
        assert!(locked_while_emitting);
    }

    #[test]
    fn a_stop_during_the_probes_preparation_reports_nothing() {
        let slot = Mutex::new(SessionInfoState::Pending);
        let stopping = std::sync::atomic::AtomicBool::new(false);
        let mut reported = false;
        let status = probe_session_info(
            || Ok(initialize_info()),
            &slot,
            &stopping,
            |_| stopping.store(true, std::sync::atomic::Ordering::SeqCst),
            |_| reported = true,
        );
        assert_eq!(status, None);
        assert!(!reported);
        assert_eq!(*slot.lock().unwrap(), SessionInfoState::Pending);
    }

    fn session_reporting_into(
        info: SessionInfoState,
    ) -> (ChatSession, Arc<Mutex<Vec<SessionInfoState>>>) {
        let mut s = ChatSession::new(
            "test-project",
            "550e8400-e29b-41d4-a716-446655440000",
            std::sync::Arc::new(std::sync::Mutex::new(None)),
        );
        s.session_info = Arc::new(Mutex::new(info));
        let reported = Arc::new(Mutex::new(Vec::new()));
        let sink = reported.clone();
        s.session_info_emitter = Some(Arc::new(move |status: SessionInfoState| {
            sink.lock().unwrap().push(status)
        }));
        (s, reported)
    }

    #[test]
    fn stopping_a_session_whose_info_is_pending_reports_it_unavailable_once() {
        let (mut s, reported) = session_reporting_into(SessionInfoState::Pending);
        s.stop().expect("stop");
        s.stop().expect("second stop");
        assert_eq!(
            *reported.lock().unwrap(),
            vec![SessionInfoState::Unavailable]
        );
        assert_eq!(s.session_info_state(), SessionInfoState::Unavailable);
    }

    #[test]
    fn stopping_a_session_whose_info_is_ready_reports_it_unavailable() {
        let ready = session_info_state_from(Ok(initialize_info()));
        assert!(matches!(ready, SessionInfoState::Ready { .. }));
        let (mut s, reported) = session_reporting_into(ready);
        s.stop().expect("stop");
        assert_eq!(
            *reported.lock().unwrap(),
            vec![SessionInfoState::Unavailable]
        );
    }

    #[test]
    fn stopping_a_session_that_reported_no_info_reports_nothing() {
        let (mut s, reported) = session_reporting_into(SessionInfoState::Unavailable);
        s.stop().expect("stop");
        assert!(reported.lock().unwrap().is_empty());
    }

    #[test]
    fn a_stop_during_the_probes_report_is_reported_after_it() {
        let (mut s, reported) = session_reporting_into(SessionInfoState::Pending);
        let slot = s.session_info.clone();
        let stopping = s.stopping.clone();
        let stop_begun = s.stopping.clone();
        let emit = s.session_info_emitter.clone().expect("emitter");
        let (in_report, reporting) = std::sync::mpsc::channel();
        let (release, released) = std::sync::mpsc::channel::<()>();
        let probe = std::thread::spawn(move || {
            probe_session_info(
                || Ok(initialize_info()),
                &slot,
                &stopping,
                |_| {},
                |status| {
                    in_report.send(()).expect("signal");
                    released.recv().expect("release");
                    emit(status);
                },
            )
        });
        reporting.recv().expect("the probe reports");
        let stopper = std::thread::spawn(move || {
            s.stop().expect("stop");
            s
        });
        while !stop_begun.load(std::sync::atomic::Ordering::SeqCst) {
            std::thread::yield_now();
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
        release.send(()).expect("release");
        assert!(probe.join().expect("probe").is_some());
        let s = stopper.join().expect("stopper");
        let reported = reported.lock().unwrap();
        assert_eq!(reported.len(), 2, "{reported:?}");
        assert!(matches!(reported[0], SessionInfoState::Ready { .. }));
        assert_eq!(reported[1], SessionInfoState::Unavailable);
        assert_eq!(s.session_info_state(), SessionInfoState::Unavailable);
    }

    #[test]
    fn a_probe_that_answers_after_the_stop_reports_nothing() {
        let (mut s, reported) = session_reporting_into(SessionInfoState::Pending);
        let slot = s.session_info.clone();
        let stopping = s.stopping.clone();
        let emit = s.session_info_emitter.clone().expect("emitter");
        s.stop().expect("stop");
        let status = probe_session_info(
            || Err(ControlError::SessionEnded),
            &slot,
            &stopping,
            |_| {},
            |status| emit(status),
        );
        assert_eq!(status, None);
        assert_eq!(
            *reported.lock().unwrap(),
            vec![SessionInfoState::Unavailable]
        );
    }

    #[test]
    fn a_process_that_ends_on_its_own_reports_its_info_unavailable_and_a_late_probe_nothing() {
        let (s, reported) = session_reporting_into(SessionInfoState::Pending);
        let emit = s.session_info_emitter.clone().expect("emitter");

        end_session_info(&s.session_info, s.session_info_emitter.as_ref());
        let status = probe_session_info(
            || Ok(initialize_info()),
            &s.session_info,
            &s.stopping,
            |_| {},
            |status| emit(status),
        );

        assert_eq!(status, None);
        assert_eq!(
            *reported.lock().unwrap(),
            vec![SessionInfoState::Unavailable]
        );
        assert_eq!(s.session_info_state(), SessionInfoState::Unavailable);
    }

    #[test]
    fn the_end_of_a_replaced_sessions_stream_reports_nothing_and_leaves_its_successor_alone() {
        let (mut old, old_reported) = session_reporting_into(SessionInfoState::Pending);
        let old_reader_slot = old.session_info.clone();
        let old_reader_emitter = old.session_info_emitter.clone();
        old.stop().expect("stop");
        let (successor, new_reported) = session_reporting_into(SessionInfoState::Pending);

        end_session_info(&old_reader_slot, old_reader_emitter.as_ref());

        assert_eq!(
            *old_reported.lock().unwrap(),
            vec![SessionInfoState::Unavailable]
        );
        assert!(new_reported.lock().unwrap().is_empty());
        assert_eq!(successor.session_info_state(), SessionInfoState::Pending);
    }

    #[test]
    fn a_stream_that_ends_before_the_pending_announcement_leaves_the_session_unavailable() {
        let (s, reported) = session_reporting_into(SessionInfoState::Pending);
        let emit = s.session_info_emitter.clone().expect("emitter");

        end_session_info(&s.session_info, s.session_info_emitter.as_ref());
        announce_pending_session_info(&s.session_info, |status| emit(status));

        assert_eq!(
            *reported.lock().unwrap(),
            vec![SessionInfoState::Unavailable]
        );
        assert_eq!(s.session_info_state(), SessionInfoState::Unavailable);
    }

    #[test]
    fn a_stream_that_ends_after_the_pending_announcement_is_reported_after_it() {
        let (s, reported) = session_reporting_into(SessionInfoState::Pending);
        let emit = s.session_info_emitter.clone().expect("emitter");

        announce_pending_session_info(&s.session_info, |status| emit(status));
        end_session_info(&s.session_info, s.session_info_emitter.as_ref());

        assert_eq!(
            *reported.lock().unwrap(),
            vec![SessionInfoState::Pending, SessionInfoState::Unavailable]
        );
    }

    #[test]
    fn a_queued_message_that_starts_the_next_turn_withholds_only_the_finished_notification() {
        assert_eq!(
            unless_next_turn_started(Some(Notification::TurnFinished), false),
            Some(Notification::TurnFinished)
        );
        assert_eq!(
            unless_next_turn_started(Some(Notification::TurnFinished), true),
            None
        );
        assert_eq!(
            unless_next_turn_started(Some(Notification::SessionError), true),
            Some(Notification::SessionError)
        );
        assert_eq!(unless_next_turn_started(None, false), None);
    }

    #[test]
    fn stop_sets_stopping_flag() {
        use std::sync::atomic::Ordering;
        let mut s = ChatSession::new(
            "test-project",
            "550e8400-e29b-41d4-a716-446655440000",
            std::sync::Arc::new(std::sync::Mutex::new(None)),
        );
        assert!(!s.stopping.load(Ordering::SeqCst));
        s.stop().unwrap();
        assert!(
            s.stopping.load(Ordering::SeqCst),
            "stop() must mark deliberate teardown so the reader stays silent"
        );
    }

    #[test]
    fn stop_is_idempotent_when_no_session_running() {
        let mut s = ChatSession::new(
            "test-project",
            "550e8400-e29b-41d4-a716-446655440000",
            std::sync::Arc::new(std::sync::Mutex::new(None)),
        );
        assert!(s.stop().is_ok());
        assert!(s.stop().is_ok());
        assert!(s.session.is_none());
        assert!(s.drain_handles.is_empty());
        assert!(s.session_log_path.is_none());
    }

    #[test]
    fn second_session_can_be_created_after_stop() {
        let mut s1 = ChatSession::new(
            "test-project",
            "550e8400-e29b-41d4-a716-446655440000",
            std::sync::Arc::new(std::sync::Mutex::new(None)),
        );
        assert!(s1.stop().is_ok());
        drop(s1);
        let mut s2 = ChatSession::new(
            "test-project",
            "550e8400-e29b-41d4-a716-446655440000",
            std::sync::Arc::new(std::sync::Mutex::new(None)),
        );
        assert!(s2.stop().is_ok());
    }

    #[test]
    fn chat_session_new_stores_project_name() {
        let session = ChatSession::new(
            "acme-corp",
            "550e8400-e29b-41d4-a716-446655440000",
            std::sync::Arc::new(std::sync::Mutex::new(None)),
        );
        assert_eq!(session.project_name, "acme-corp");
    }

    #[test]
    fn chat_session_new_has_no_session_log_path() {
        let session = ChatSession::new(
            "test-project",
            "550e8400-e29b-41d4-a716-446655440000",
            std::sync::Arc::new(std::sync::Mutex::new(None)),
        );
        assert!(session.session_log_path.is_none());
        assert!(session.drain_handles.is_empty());
    }

    #[test]
    fn chat_session_stop_on_new_does_not_create_log_file() {
        let tmp = tempfile::tempdir().unwrap();
        let log_path = tmp
            .path()
            .join(".speedwave/logs/default/claude-session.log");
        let mut session = ChatSession::new(
            "default",
            "550e8400-e29b-41d4-a716-446655440000",
            std::sync::Arc::new(std::sync::Mutex::new(None)),
        );
        session.stop().unwrap();
        assert!(
            !log_path.exists(),
            "stop() on fresh session should not create log file"
        );
    }

    #[test]
    fn chat_session_exposes_tab_id_and_shares_the_transcript_slot() {
        let slot = std::sync::Arc::new(std::sync::Mutex::new(None));
        let session =
            ChatSession::new("acme", "550e8400-e29b-41d4-a716-446655440000", slot.clone());
        assert_eq!(session.tab_id, "550e8400-e29b-41d4-a716-446655440000");
        *slot.lock().unwrap() = Some("sid-1".to_string());
        assert_eq!(session.transcript.lock().unwrap().as_deref(), Some("sid-1"));
    }

    #[test]
    fn a_new_session_lets_its_first_turn_go_at_once() {
        let session = ChatSession::new(
            "test-project",
            "550e8400-e29b-41d4-a716-446655440000",
            std::sync::Arc::new(std::sync::Mutex::new(None)),
        );

        assert!(session
            .first_turn_gate()
            .wait(std::time::Duration::from_millis(0)));
    }

    #[test]
    fn a_held_first_turn_goes_once_the_switch_is_answered() {
        let gate = FirstTurnGate::closed();
        let releaser = {
            let gate = gate.clone();
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(50));
                gate.release();
            })
        };

        assert!(gate.wait(std::time::Duration::from_secs(5)));
        releaser.join().unwrap();
    }

    #[test]
    fn a_held_first_turn_stops_waiting_at_its_limit() {
        let gate = FirstTurnGate::closed();
        let started = std::time::Instant::now();

        assert!(!gate.wait(std::time::Duration::from_millis(30)));
        assert!(started.elapsed() >= std::time::Duration::from_millis(30));
    }

    #[test]
    fn interrupt_without_active_session_errors() {
        let s = ChatSession::new(
            "test-project",
            "550e8400-e29b-41d4-a716-446655440000",
            std::sync::Arc::new(std::sync::Mutex::new(None)),
        );
        let err = s
            .interrupt()
            .expect_err("expected 'no active session' when stdin not set");
        assert!(
            err.to_string().contains("no active session"),
            "unexpected error: {err}"
        );
    }

    fn finished_turn() -> StreamEvent {
        StreamEvent::Result {
            session_id: "sess-1".to_string(),
            total_cost: None,
            usage: None,
            result_text: None,
            context_window_size: None,
            assistant_uuid: None,
            turn_usage: None,
            turn_cost: None,
            model: None,
            context_usage: None,
            response_ids: Vec::new(),
        }
    }

    fn error_event(turn_ended: bool) -> StreamEvent {
        StreamEvent::Error {
            content: "overloaded".to_string(),
            turn_ended,
            kind: None,
            response_ids: Vec::new(),
        }
    }

    fn holds_the_turn_awake(hold: &TurnHold) -> bool {
        hold.0.lock().unwrap().is_some()
    }

    #[test]
    fn a_chat_turn_keeps_the_computer_awake_from_its_message_to_its_end() {
        let hold = TurnHold::default();
        assert!(
            !holds_the_turn_awake(&hold),
            "an idle session that waits for its first message must let the computer sleep"
        );
        hold.hold();
        hold.hold();
        assert!(holds_the_turn_awake(&hold));
        hold.release();
        assert!(!holds_the_turn_awake(&hold));
    }

    #[test]
    fn a_finished_turn_or_a_turn_ending_error_names_its_notification() {
        assert_eq!(
            turn_end_notification(&StreamEvent::Text {
                content: "hi".to_string()
            }),
            None
        );
        assert_eq!(
            turn_end_notification(&finished_turn()),
            Some(Notification::TurnFinished)
        );
        assert_eq!(
            turn_end_notification(&error_event(true)),
            Some(Notification::SessionError)
        );
        assert_eq!(
            turn_end_notification(&error_event(false)),
            None,
            "an error that leaves the turn running is not the end of the session's work"
        );
    }

    #[test]
    fn the_session_id_of_a_result_or_an_init_names_the_transcript_and_an_empty_one_does_not() {
        assert_eq!(transcript_id_of(&finished_turn()), Some("sess-1"));
        let init = StreamEvent::SystemInit {
            model: "m".to_string(),
            session_id: Some("sess-2".to_string()),
            slash_commands: None,
        };
        assert_eq!(transcript_id_of(&init), Some("sess-2"));
        let init_without_id = StreamEvent::SystemInit {
            model: "m".to_string(),
            session_id: None,
            slash_commands: None,
        };
        assert_eq!(transcript_id_of(&init_without_id), None);
        let StreamEvent::Result {
            total_cost, usage, ..
        } = finished_turn()
        else {
            panic!("a finished turn is a result");
        };
        let empty = StreamEvent::Result {
            session_id: String::new(),
            total_cost,
            usage,
            result_text: None,
            context_window_size: None,
            assistant_uuid: None,
            turn_usage: None,
            turn_cost: None,
            model: None,
            context_usage: None,
            response_ids: Vec::new(),
        };
        assert_eq!(transcript_id_of(&empty), None);
    }

    #[test]
    fn a_session_that_was_not_started_has_no_harness_to_talk_to() {
        let s = ChatSession::new(
            "test-project",
            "550e8400-e29b-41d4-a716-446655440000",
            Arc::new(Mutex::new(None)),
        );
        assert_eq!(s.session_info_state(), SessionInfoState::Unavailable);
        let err = s.harness().err().expect("no session yet");
        assert!(err.to_string().contains("no active session"), "{err}");
        let blocks = [WireContentBlock::Text {
            text: "hi".to_string(),
        }];
        let err = s.send_message(&blocks).expect_err("no session yet");
        assert!(err.to_string().contains("no active session"), "{err}");
        assert!(
            !holds_the_turn_awake(&s.turn_hold),
            "a message that did not go out holds nothing"
        );
        let err = s
            .submit_question_answer("tool-x", 0, "yes")
            .expect_err("no session yet");
        assert!(err.to_string().contains("no active session"), "{err}");
        assert!(!holds_the_turn_awake(&s.turn_hold));
    }

    #[test]
    fn a_new_session_holds_nothing_awake_and_a_stop_leaves_it_so() {
        let mut s = ChatSession::new(
            "test-project",
            "550e8400-e29b-41d4-a716-446655440000",
            Arc::new(Mutex::new(None)),
        );
        s.turn_hold.hold();
        s.stop().unwrap();
        assert!(!holds_the_turn_awake(&s.turn_hold));
    }
}

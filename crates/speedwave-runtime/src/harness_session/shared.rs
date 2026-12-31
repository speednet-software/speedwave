use super::control::SUBTYPE_SET_MODEL;
use super::control::{
    control_outcome, generated_title, ControlError, ModelSwitchOutcome, Timeouts,
};
use super::events::{classify, Incoming, StreamEvent};
use super::launch::{soft_impose_target, Provider};
use super::permission::{decide, PermissionAsk};
use super::replies::{Pending, Replies, Reply, WaitError};
use super::types::{
    OperationError, OperationFailure, RunningOn, SessionEnd, SessionError, SessionEvent,
};
use crate::defaults::{is_model_alias, resolve_model_alias};
use serde_json::Value;
use speedwave_harness_protocol::{encode_core_line, AdapterMessage, CoreMessage, LineError};
use speedwave_llm_config::ConversationPair;
use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

const UNEXPECTED_END: &str =
    "Claude session ended unexpectedly. Check the session log for details.";
const LINE_DROPPED: &str =
    "Speedwave dropped a message of the harness that it could not read. Check the session log for details.";
const LINE_DROPPED_TURN_ENDED: &str =
    "Speedwave could not read a message of the harness and ended the turn. Check the session log for details.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct ExitInfo {
    pub(super) exit_code: Option<i32>,
    pub(super) signal: Option<i32>,
}

pub(super) struct ModelGate {
    open: Mutex<bool>,
    changed: Condvar,
}

pub(super) struct Shared {
    writer: Mutex<Option<Box<dyn Write + Send>>>,
    pub(super) replies: Arc<Replies>,
    events: Sender<SessionEvent>,
    awaited: AtomicBool,
    turn_open: AtomicBool,
    discarding: AtomicBool,
    stopping: AtomicBool,
    ended: Mutex<Option<ExitInfo>>,
    pub(super) gate: ModelGate,
    settled: AtomicBool,
    provider: Provider,
    launched: RunningOn,
    running: Mutex<RunningOn>,
    pub(super) timeouts: Timeouts,
}

pub(super) struct PendingControl {
    pending: Pending,
    subtype: &'static str,
    timeout: Duration,
    margin: Duration,
}

/// A request for a session title that waits for its answer.
pub struct PendingTitle(pub(super) PendingControl);

impl ModelGate {
    fn open() -> Self {
        Self {
            open: Mutex::new(true),
            changed: Condvar::new(),
        }
    }

    pub(super) fn close(&self) {
        *lock(&self.open) = false;
    }

    pub(super) fn release(&self) {
        *lock(&self.open) = true;
        self.changed.notify_all();
    }

    pub(super) fn wait(&self, limit: Duration) -> bool {
        let guard = lock(&self.open);
        let (guard, _) = self
            .changed
            .wait_timeout_while(guard, limit, |open| !*open)
            .unwrap_or_else(PoisonError::into_inner);
        *guard
    }
}

pub(super) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Shared {
    pub(super) fn new(
        writer: Box<dyn Write + Send>,
        events: Sender<SessionEvent>,
        provider: Provider,
        conversation: ConversationPair,
        timeouts: Timeouts,
    ) -> Self {
        let launched = RunningOn {
            pair: conversation,
            kind: provider.kind,
        };
        Self {
            writer: Mutex::new(Some(writer)),
            replies: Arc::new(Replies::default()),
            events,
            awaited: AtomicBool::new(true),
            turn_open: AtomicBool::new(false),
            discarding: AtomicBool::new(false),
            stopping: AtomicBool::new(false),
            ended: Mutex::new(None),
            gate: ModelGate::open(),
            settled: AtomicBool::new(false),
            provider,
            running: Mutex::new(launched.clone()),
            launched,
            timeouts,
        }
    }

    pub(super) fn emit(&self, event: SessionEvent) {
        let _ = self.events.send(event);
    }

    fn is_stopping(&self) -> bool {
        self.stopping.load(Ordering::SeqCst)
    }

    pub(super) fn mark_stopping(&self) {
        self.stopping.store(true, Ordering::SeqCst);
    }

    pub(super) fn close_writer(&self) {
        lock(&self.writer).take();
    }

    pub(super) fn awaiting_turn(&self) {
        self.awaited.store(true, Ordering::SeqCst);
        self.turn_open.store(true, Ordering::SeqCst);
        self.discarding.store(false, Ordering::SeqCst);
    }

    pub(super) fn catalog_id(&self, wire_id: &str) -> String {
        crate::model_id::normalize_observed(wire_id, &self.provider.entry_id)
    }

    pub(super) fn launched_on_anthropic(&self) -> bool {
        self.provider.kind.is_anthropic()
    }

    pub(super) fn other_entries(&self) -> Vec<String> {
        self.provider
            .other_entries
            .iter()
            .map(|(id, _)| id.clone())
            .collect()
    }

    pub(super) fn wire_id(&self, catalog_id: &str) -> String {
        crate::model_id::wire_model_id(self.provider.kind, &self.provider.entry_id, catalog_id)
    }

    pub(super) fn running_on(&self) -> RunningOn {
        lock(&self.running).clone()
    }

    pub(super) fn note_model(&self, asked: &str, context_tokens: Option<u32>) {
        if speedwave_llm_config::is_valid_model(asked) {
            let mut running = lock(&self.running);
            *running = self.switched(&running.pair, asked, context_tokens);
            self.emit(SessionEvent::Switched(running.clone()));
        }
    }

    fn switched(
        &self,
        running: &ConversationPair,
        asked: &str,
        context_tokens: Option<u32>,
    ) -> RunningOn {
        let own = self.provider.entry_id.as_str();
        let on_own = |pair| RunningOn {
            pair,
            kind: self.provider.kind,
        };
        match self.provider.other_entry_of(asked) {
            Some((entry, kind, model)) => RunningOn {
                pair: running.on_model(entry, model, context_tokens),
                kind,
            },
            None if self.provider.kind.is_anthropic() => {
                on_own(running.on_model(own, &resolve_model_alias(asked), None))
            }
            None if is_model_alias(asked) => self.launched.clone(),
            None => on_own(running.on_model(own, &self.catalog_id(asked), context_tokens)),
        }
    }

    pub(super) fn settle_model(&self) {
        self.settled.store(true, Ordering::SeqCst);
    }

    pub(super) fn write(&self, message: &CoreMessage) -> Result<(), SessionError> {
        let line = encode_core_line(message).map_err(|e| SessionError::Invalid(e.to_string()))?;
        let mut guard = lock(&self.writer);
        match guard.as_mut() {
            Some(writer) => writer
                .write_all(line.as_bytes())
                .and_then(|()| writer.flush())
                .map_err(|e| SessionError::Write(e.to_string())),
            None => Err(self.not_running()),
        }
    }

    fn not_running(&self) -> SessionError {
        match *lock(&self.ended) {
            Some(exit) => SessionError::Ended(describe_exit(exit)),
            None => SessionError::NotRunning,
        }
    }

    pub(super) fn ensure_running(&self) -> Result<(), SessionError> {
        match *lock(&self.ended) {
            Some(exit) => Err(SessionError::Ended(describe_exit(exit))),
            None => Ok(()),
        }
    }

    pub(super) fn begin_control(
        self: &Arc<Self>,
        subtype: &'static str,
        timeout: Duration,
        build: impl FnOnce(String) -> CoreMessage,
    ) -> Result<PendingControl, ControlError> {
        let pending = self
            .replies
            .register(subtype)
            .ok_or(ControlError::SessionEnded)?;
        let message = build(pending.id().to_string());
        self.write(&message)
            .map_err(|e| ControlError::Write(e.to_string()))?;
        Ok(PendingControl {
            pending,
            subtype,
            timeout,
            margin: self.timeouts.margin,
        })
    }

    pub(super) fn operation(
        &self,
        kind: &'static str,
        build: impl FnOnce(String) -> CoreMessage,
    ) -> Result<Pending, OperationError> {
        let pending = self
            .replies
            .register(kind)
            .ok_or_else(OperationError::ended)?;
        let message = build(pending.id().to_string());
        self.write(&message)
            .map_err(|e| OperationError::new(OperationFailure::Unavailable, e.to_string()))?;
        Ok(pending)
    }

    pub(super) fn on_message(self: &Arc<Self>, message: AdapterMessage) {
        match classify(message) {
            Incoming::Stream(event) => self.on_stream(event),
            Incoming::Reply { request_id, reply } => {
                if !self.replies.deliver(&request_id, reply) {
                    log::debug!("dropped an adapter answer nobody waits for");
                }
            }
            Incoming::Permission(ask) => self.answer_permission(&ask),
            Incoming::ModelAccepted(model) => self.note_model(&model, None),
            Incoming::Ended { exit_code, signal } => self.end(ExitInfo { exit_code, signal }),
            Incoming::Ignored => {}
        }
    }

    fn on_stream(self: &Arc<Self>, event: StreamEvent) {
        if event.starts_turn() {
            self.turn_open.store(true, Ordering::SeqCst);
            self.discarding.store(false, Ordering::SeqCst);
        }
        if self.discarding.load(Ordering::SeqCst) && event.belongs_to_a_turn() {
            log::debug!("dropped an event of a turn that ended on an unreadable line");
        } else {
            self.accept(event);
        }
    }

    fn accept(self: &Arc<Self>, event: StreamEvent) {
        if event.starts_turn() {
            self.awaited.store(true, Ordering::SeqCst);
        }
        if event.ends_awaiting() {
            self.awaited.store(false, Ordering::SeqCst);
            self.turn_open.store(false, Ordering::SeqCst);
        }
        if let StreamEvent::SystemInit { model, .. } = &event {
            self.impose_after_init(model);
        }
        self.emit(SessionEvent::Stream(Box::new(event)));
    }

    fn impose_after_init(self: &Arc<Self>, observed: &str) {
        if observed.is_empty() {
            return;
        }
        let target = soft_impose_target(
            self.provider.kind,
            &self.provider.entry_id,
            self.provider.entry_model.as_deref(),
            observed,
        );
        if let Some(model) = target {
            self.impose(&model, false);
        }
    }

    pub(super) fn impose(self: &Arc<Self>, model: &str, release_gate: bool) -> bool {
        if self.settled.swap(true, Ordering::SeqCst) {
            return false;
        }
        let began = self.begin_control(SUBTYPE_SET_MODEL, self.timeouts.set_model, |request_id| {
            CoreMessage::SetModel {
                request_id,
                model: model.to_string(),
            }
        });
        match began {
            Ok(pending) => {
                log::info!("soft-imposing {model} with a set_model control request");
                self.report_impose(pending, model.to_string(), release_gate);
                true
            }
            Err(e) => {
                log::error!("the soft-impose set_model request was not written: {e}");
                false
            }
        }
    }

    fn report_impose(self: &Arc<Self>, pending: PendingControl, model: String, release: bool) {
        let shared = Arc::clone(self);
        std::thread::spawn(move || {
            let failure = ModelSwitchOutcome::failure(ModelSwitchOutcome::of(pending.wait()));
            match &failure {
                None => log::info!("Claude Code switched the session to {model}"),
                Some(reason) => log::warn!("the soft-impose to {model} did not apply: {reason}"),
            }
            if let Some(reason) = failure {
                if shared.is_stopping() {
                    log::info!(
                        "the session stopped before Claude Code answered the switch to {model}"
                    );
                } else {
                    shared.emit(SessionEvent::ModelSwitchFailed { model, reason });
                }
            }
            if release {
                shared.gate.release();
            }
        });
    }

    fn answer_permission(&self, ask: &PermissionAsk) {
        let message = CoreMessage::AnswerPermission {
            request_id: ask.request_id.clone(),
            decision: decide(ask),
        };
        if let Err(e) = self.write(&message) {
            log::error!("the permission decision was not written: {e}");
            self.emit(SessionEvent::Stream(Box::new(StreamEvent::error(format!(
                "Failed to write the permission decision to the harness: {e}"
            )))));
        }
    }

    pub(super) fn bad_line(&self, error: &LineError) {
        log::warn!("dropped a line of the harness adapter: {error}");
        let turn_ended = self.turn_open.swap(false, Ordering::SeqCst);
        let content = if turn_ended {
            self.awaited.store(false, Ordering::SeqCst);
            self.discarding.store(true, Ordering::SeqCst);
            LINE_DROPPED_TURN_ENDED
        } else {
            LINE_DROPPED
        };
        self.emit(SessionEvent::Stream(Box::new(StreamEvent::Error {
            content: content.to_string(),
            turn_ended,
            kind: None,
            response_ids: Vec::new(),
        })));
    }

    fn first_end(&self, exit: ExitInfo) -> bool {
        let mut ended = lock(&self.ended);
        let first = ended.is_none();
        if first {
            *ended = Some(exit);
        }
        first
    }

    pub(super) fn end(&self, exit: ExitInfo) {
        if !self.first_end(exit) {
            return;
        }
        self.replies.close();
        self.close_writer();
        let stop_requested = self.is_stopping();
        let error_surfaced = !stop_requested && self.awaited.load(Ordering::SeqCst);
        if error_surfaced {
            log::warn!("the harness session ended without a result");
            self.emit(SessionEvent::Stream(Box::new(StreamEvent::error(
                UNEXPECTED_END,
            ))));
        }
        self.gate.release();
        self.emit(SessionEvent::Ended(SessionEnd {
            exit_code: exit.exit_code,
            signal: exit.signal,
            stop_requested,
            error_surfaced,
        }));
    }
}

impl PendingControl {
    pub(super) fn wait(self) -> Result<Value, ControlError> {
        match self.pending.next(self.timeout + self.margin) {
            Ok(Reply::Control(result)) => control_outcome(result),
            Ok(_) => Err(ControlError::Malformed(
                "the answer was not a control answer".to_string(),
            )),
            Err(WaitError::Closed) => Err(ControlError::SessionEnded),
            Err(WaitError::TimedOut) => Err(ControlError::Timeout {
                subtype: self.subtype.to_string(),
                timeout: self.timeout,
            }),
        }
    }
}

impl PendingTitle {
    /// Waits for the title; `None` when the harness generated none.
    pub fn wait(self) -> Result<Option<String>, ControlError> {
        self.0.wait().map(|answer| generated_title(&answer))
    }
}

fn describe_exit(exit: ExitInfo) -> String {
    if crate::resources::is_oom_status(exit.exit_code, exit.signal) {
        return crate::resources::OOM_MESSAGE.to_string();
    }
    match (exit.exit_code, exit.signal) {
        (Some(code), _) => format!("session exited (exit status: {code})"),
        (None, Some(signal)) => format!("session exited (signal: {signal})"),
        (None, None) => "session exited".to_string(),
    }
}

use speedwave_harness_protocol::{CommandInfo, ControlResult, HistoryMessage, OperationError};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

#[derive(Debug)]
pub(super) enum Reply {
    Control(ControlResult),
    Commands(Vec<CommandInfo>),
    History {
        messages: Vec<HistoryMessage>,
        last: bool,
    },
    Session(Option<String>),
    Failed(OperationError),
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum WaitError {
    Closed,
    TimedOut,
}

#[derive(Default)]
struct Table {
    waiting: HashMap<String, Sender<Reply>>,
    closed: bool,
}

#[derive(Default)]
pub(super) struct Replies {
    table: Mutex<Table>,
}

impl Replies {
    fn lock(&self) -> std::sync::MutexGuard<'_, Table> {
        self.table.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn register(self: &Arc<Self>, kind: &'static str) -> Option<Pending> {
        let request_id = next_request_id(kind);
        let (tx, rx) = mpsc::channel();
        let mut table = self.lock();
        if table.closed {
            None
        } else {
            table.waiting.insert(request_id.clone(), tx);
            Some(Pending {
                replies: Arc::clone(self),
                request_id,
                rx,
            })
        }
    }

    pub(super) fn deliver(&self, request_id: &str, reply: Reply) -> bool {
        let mut table = self.lock();
        let keeps_waiting = matches!(&reply, Reply::History { last: false, .. });
        let waiter = if keeps_waiting {
            table.waiting.get(request_id).cloned()
        } else {
            table.waiting.remove(request_id)
        };
        drop(table);
        match waiter {
            Some(waiter) => waiter.send(reply).is_ok(),
            None => false,
        }
    }

    pub(super) fn close(&self) {
        let mut table = self.lock();
        table.closed = true;
        table.waiting.clear();
    }

    fn forget(&self, request_id: &str) {
        self.lock().waiting.remove(request_id);
    }
}

pub(super) struct Pending {
    replies: Arc<Replies>,
    request_id: String,
    rx: Receiver<Reply>,
}

impl Pending {
    pub(super) fn id(&self) -> &str {
        &self.request_id
    }

    pub(super) fn next(&self, timeout: Duration) -> Result<Reply, WaitError> {
        match self.rx.recv_timeout(timeout) {
            Ok(reply) => Ok(reply),
            Err(RecvTimeoutError::Timeout) => Err(WaitError::TimedOut),
            Err(RecvTimeoutError::Disconnected) => Err(WaitError::Closed),
        }
    }
}

impl Drop for Pending {
    fn drop(&mut self) {
        self.replies.forget(&self.request_id);
    }
}

fn next_request_id(kind: &str) -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(1);
    format!("req_{kind}_{}", COUNTER.fetch_add(1, Ordering::Relaxed))
}

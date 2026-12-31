use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::SyncSender;
use std::sync::Arc;
use std::time::Duration;

use crate::client::Client;
use crate::events::{parse_event, ServerEvent};
use crate::sse::{Frame, FrameReader};

#[derive(Debug, Clone, Copy)]
/// Backoff of the event stream.
pub struct Reconnect {
    /// Wait before the first retry.
    pub initial: Duration,
    /// Longest wait between retries.
    pub max: Duration,
    /// Consecutive failed connects after which the stream is reported lost.
    pub give_up_after: u32,
}

impl Default for Reconnect {
    fn default() -> Self {
        Self {
            initial: Duration::from_millis(100),
            max: Duration::from_secs(5),
            give_up_after: 30,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum StreamItem {
    Event(ServerEvent),
    Reconnected,
    Oversize,
    Lost,
}

pub(crate) struct StreamTask {
    pub client: Client,
    pub backoff: Reconnect,
    pub stop: Arc<AtomicBool>,
}

pub(crate) fn spawn_stream<F>(task: StreamTask, connected: SyncSender<()>, deliver: F)
where
    F: Fn(StreamItem) -> bool + Send + 'static,
{
    std::thread::spawn(move || run(&task, &connected, &deliver));
}

fn run<F: Fn(StreamItem) -> bool>(task: &StreamTask, connected: &SyncSender<()>, deliver: &F) {
    let mut failures = 0u32;
    let mut first = true;
    let mut delay = task.backoff.initial;
    let mut alive = true;
    while alive && !task.stop.load(Ordering::Relaxed) {
        match task.client.event_stream() {
            Ok(reader) => {
                failures = 0;
                delay = task.backoff.initial;
                alive = if first {
                    let _ = connected.try_send(());
                    true
                } else {
                    deliver(StreamItem::Reconnected)
                };
                first = false;
                alive = alive && read_frames(FrameReader::new(reader), task, deliver);
            }
            Err(_) => failures += 1,
        }
        if failures >= task.backoff.give_up_after {
            deliver(StreamItem::Lost);
            alive = false;
        }
        if alive && !task.stop.load(Ordering::Relaxed) {
            std::thread::sleep(delay);
            delay = (delay * 2).min(task.backoff.max);
        }
    }
}

fn read_frames<R: std::io::BufRead, F: Fn(StreamItem) -> bool>(
    mut frames: FrameReader<R>,
    task: &StreamTask,
    deliver: &F,
) -> bool {
    let mut alive = true;
    while alive && !task.stop.load(Ordering::Relaxed) {
        alive = match frames.next_frame() {
            Ok(Some(Frame::Data(text))) => {
                parse_event(&text).is_none_or(|event| deliver(StreamItem::Event(event)))
            }
            Ok(Some(Frame::Oversize)) => deliver(StreamItem::Oversize),
            Ok(None) | Err(_) => break,
        };
    }
    alive
}

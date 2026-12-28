use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

use super::demand::Demand;
use super::service::DetectorHost;
use super::stacks::demand_for_running_stacks;

const GUARDIAN_INTERVAL: Duration = Duration::from_secs(5);
const POLICY_CHECK_EVERY_TICKS: u32 = 12;

struct Every {
    period: u32,
    seen: u32,
}

impl Every {
    fn new(period: u32) -> Self {
        Self { period, seen: 0 }
    }

    fn is_due(&mut self) -> bool {
        self.seen += 1;
        let due = self.seen >= self.period;
        if due {
            self.seen = 0;
        }
        due
    }
}

/// Keeps the detector served while it lives.
pub struct Guardian {
    stop: Option<Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

impl Guardian {
    /// Watches the running stacks.
    pub fn watch_running_stacks(host: Arc<DetectorHost>) -> anyhow::Result<Self> {
        Self::watch_session(Some(host), || {})
    }

    /// Watches the running stacks when a detector is wanted and runs the check about once a minute.
    pub fn watch_session(
        host: Option<Arc<DetectorHost>>,
        check: impl FnMut() + Send + 'static,
    ) -> anyhow::Result<Self> {
        Self::spawn_with(host, check, || {
            demand_for_running_stacks(&crate::runtime::detect_runtime())
        })
    }

    fn spawn_with(
        host: Option<Arc<DetectorHost>>,
        mut check: impl FnMut() + Send + 'static,
        demand: impl Fn() -> Demand + Send + 'static,
    ) -> anyhow::Result<Self> {
        let mut last_failure: Option<String> = None;
        let mut cadence = Every::new(POLICY_CHECK_EVERY_TICKS);
        Self::spawn_ticking(GUARDIAN_INTERVAL, move || {
            if let Some(host) = &host {
                let failure = host.ensure(&demand).err().map(|e| format!("{e:#}"));
                if failure != last_failure {
                    if let Some(reason) = &failure {
                        log::warn!(
                            "PII NER detector guardian could not start the detector: {reason}"
                        );
                    }
                    last_failure = failure;
                }
            }
            if cadence.is_due() {
                check();
            }
        })
    }

    fn spawn_ticking(
        interval: Duration,
        mut tick: impl FnMut() + Send + 'static,
    ) -> anyhow::Result<Self> {
        let (stop, stopped) = mpsc::channel::<()>();
        let thread = std::thread::Builder::new()
            .name("pii_ner::guardian".into())
            .spawn(move || {
                while matches!(
                    stopped.recv_timeout(interval),
                    Err(RecvTimeoutError::Timeout)
                ) {
                    tick();
                }
            })?;
        Ok(Self {
            stop: Some(stop),
            thread: Some(thread),
        })
    }
}

impl Drop for Guardian {
    fn drop(&mut self) {
        drop(self.stop.take());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "test code")]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    #[test]
    fn the_check_is_due_on_every_nth_tick_only() {
        let mut every = Every::new(3);

        let due: Vec<bool> = (0..7).map(|_| every.is_due()).collect();

        assert_eq!(due, [false, false, true, false, false, true, false]);
    }

    #[test]
    fn the_guardian_ticks_until_it_is_dropped() {
        let ticks = Arc::new(AtomicU32::new(0));
        let counter = Arc::clone(&ticks);
        let guardian = Guardian::spawn_ticking(Duration::from_millis(10), move || {
            counter.fetch_add(1, Ordering::SeqCst);
        })
        .unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while ticks.load(Ordering::SeqCst) < 3 && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(ticks.load(Ordering::SeqCst) >= 3);

        drop(guardian);
        let after_drop = ticks.load(Ordering::SeqCst);
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(ticks.load(Ordering::SeqCst), after_drop);
    }
}

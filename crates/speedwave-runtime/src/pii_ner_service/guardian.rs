use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

use super::demand::Demand;
use super::service::DetectorHost;
use super::stacks::demand_for_running_stacks;

const GUARDIAN_INTERVAL: Duration = Duration::from_secs(5);

/// A thread that starts the detector in this process whenever nobody serves it, until dropped.
pub struct Guardian {
    stop: Option<Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

impl Guardian {
    /// Checks every few seconds that a process serves the detector while `demand` asks for it.
    pub fn spawn(
        host: Arc<DetectorHost>,
        demand: impl Fn() -> Demand + Send + 'static,
    ) -> anyhow::Result<Self> {
        let mut last_failure: Option<String> = None;
        Self::spawn_ticking(GUARDIAN_INTERVAL, move || {
            let outcome = host.ensure(&demand);
            let failure = outcome.err().map(|e| format!("{e:#}"));
            if failure != last_failure {
                if let Some(reason) = &failure {
                    log::warn!("PII NER detector guardian could not start the detector: {reason}");
                }
                last_failure = failure;
            }
        })
    }

    /// Watches the running stacks of every project with a PII NER policy.
    pub fn watch_running_stacks(host: Arc<DetectorHost>) -> anyhow::Result<Self> {
        Self::spawn(host, || {
            demand_for_running_stacks(&crate::runtime::detect_runtime())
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

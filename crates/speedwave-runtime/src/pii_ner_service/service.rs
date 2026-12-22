use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use anyhow::Context;
use tokio::sync::broadcast;

use super::demand::{bind_plan, holder_missing, BindPlan, Demand};
use super::server::{
    build_router, production_loader, DetectorState, Loader, ServiceState, MAX_BODY_BYTES,
};
use crate::consts;
use crate::host_listener::{bind_with_retry, load_or_create_persistent_token};
use crate::host_mcp_process::lock::{self, LockFile, LockService};
use crate::mirror_relay::RelayedPort;

const WATCHDOG_INTERVAL: Duration = Duration::from_secs(5);
const START_LOCK_FILE: &str = "pii-ner.start.lock";

#[derive(Clone, Copy, PartialEq, Eq)]
enum LockDisposition {
    Remove,
    Keep,
}

pub(super) struct PiiNerService {
    port: u16,
    lock_path: PathBuf,
    shutdown_tx: Option<broadcast::Sender<()>>,
    watchdog_stop: Option<std::sync::mpsc::Sender<()>>,
    server_thread: Option<JoinHandle<()>>,
    watchdog_thread: Option<JoinHandle<()>>,
    relay: Option<Arc<RelayedPort>>,
    state: Arc<ServiceState>,
}

/// The detector this process serves, if any.
#[derive(Default)]
pub struct DetectorHost {
    slot: Mutex<Option<PiiNerService>>,
}

impl DetectorHost {
    /// Starts the detector in this process when `demand` asks for one and no process serves it;
    /// `demand` is evaluated only when no process does.
    pub fn ensure(&self, demand: impl FnOnce() -> Demand) -> anyhow::Result<()> {
        self.ensure_in(consts::data_dir(), demand, production_loader)
    }

    /// Stops the detector and removes its lock file.
    pub fn stop(&self) {
        self.stop_with(LockDisposition::Remove);
    }

    /// Stops the detector at process exit and leaves the lock file, so that the next process
    /// to take it over binds the same port.
    pub fn release_at_exit(&self) {
        self.stop_with(LockDisposition::Keep);
    }

    pub(super) fn ensure_in(
        &self,
        data_dir: &Path,
        demand: impl FnOnce() -> Demand,
        loader: fn() -> Loader,
    ) -> anyhow::Result<()> {
        let mut slot = self.slot();
        let held_here = slot.is_some();
        let live_elsewhere =
            !held_here && crate::compose::live_pii_ner_service_in(data_dir).is_some();
        let mut result = Ok(());
        if holder_missing(held_here, live_elsewhere) {
            result = start_exclusive(data_dir, demand(), loader).map(|started| {
                *slot = started;
            });
        }
        result
    }

    #[cfg(test)]
    pub(super) fn port(&self) -> Option<u16> {
        self.slot().as_ref().map(PiiNerService::port)
    }

    fn stop_with(&self, disposition: LockDisposition) {
        let mut slot = self.slot();
        if let Some(mut service) = slot.take() {
            match service.stop(disposition) {
                Ok(()) => log::info!("PII NER detector service stopped"),
                Err(e) => log::warn!("PII NER detector service stop failed: {e}"),
            }
        }
    }

    fn slot(&self) -> std::sync::MutexGuard<'_, Option<PiiNerService>> {
        self.slot
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

fn start_exclusive(
    data_dir: &Path,
    demand: Demand,
    loader: fn() -> Loader,
) -> anyhow::Result<Option<PiiNerService>> {
    speedwave_fs::with_file_lock_in(&data_dir.join(START_LOCK_FILE), || {
        let lock_path = data_dir.join(consts::PII_NER_LOCK_FILE);
        let lock_port = lock::read(&lock_path, LockService::PiiNer).map(|l| l.port);
        let plan = bind_plan(demand, lock_port);
        let mut started = None;
        if crate::compose::live_pii_ner_service_in(data_dir).is_none() {
            if let Some(plan) = plan {
                let service = PiiNerService::start(data_dir, plan, loader())?;
                log::info!(
                    "PII NER detector service listening on port {}",
                    service.port()
                );
                started = Some(service);
            }
        }
        Ok(started)
    })
}

impl PiiNerService {
    fn start(data_dir: &Path, plan: BindPlan, loader: Loader) -> anyhow::Result<Self> {
        crate::firewall::ensure_firewall_rule();
        let lock_path = data_dir.join(consts::PII_NER_LOCK_FILE);
        let listener = bind_listener(plan)?;
        let port = listener.local_addr()?.port();
        let token =
            load_or_create_persistent_token(Some(&data_dir.join(consts::PII_NER_AUTH_TOKEN_FILE)))?;
        let state = ServiceState::new(DetectorState::Loading, token.clone());

        let (shutdown_tx, _) = broadcast::channel(1);
        let (ready_tx, ready_rx) = std::sync::mpsc::channel();
        let router = build_router(Arc::clone(&state), MAX_BODY_BYTES);
        let mut server_shutdown = shutdown_tx.subscribe();
        let server_thread = std::thread::Builder::new()
            .name("pii_ner::serve".into())
            .spawn(move || {
                let rt = match tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                {
                    Ok(r) => r,
                    Err(e) => {
                        let _ = ready_tx.send(Err(format!("tokio runtime: {e}")));
                        return;
                    }
                };
                rt.block_on(async move {
                    listener.set_nonblocking(true).ok();
                    let listener = match tokio::net::TcpListener::from_std(listener) {
                        Ok(l) => l,
                        Err(e) => {
                            let _ = ready_tx.send(Err(format!("TcpListener::from_std: {e}")));
                            return;
                        }
                    };
                    let _ = ready_tx.send(Ok(()));
                    let serve = axum::serve(listener, router).with_graceful_shutdown(async move {
                        let _ = server_shutdown.recv().await;
                    });
                    if let Err(e) = serve.await {
                        log::error!("PII NER detector server stopped with an error: {e}");
                    }
                });
            })?;
        match ready_rx.recv_timeout(Duration::from_secs(2)) {
            Ok(Ok(())) => {}
            Ok(Err(e)) => anyhow::bail!("PII NER detector server failed to start: {e}"),
            Err(e) => anyhow::bail!("PII NER detector server ready signal timed out: {e}"),
        }

        let relay = Arc::new(RelayedPort::new(port));
        let lock = LockFile::new(LockService::PiiNer, std::process::id(), port, token);
        if let Err(e) = lock::write(&lock_path, &lock) {
            let _ = shutdown_tx.send(());
            let _ = server_thread.join();
            return Err(e).context("writing the pii-ner lock; service rolled back");
        }

        let watchdog_lock_path = lock_path.clone();
        let watchdog_relay = Arc::clone(&relay);
        let (watchdog_stop, watchdog_rx) = std::sync::mpsc::channel::<()>();
        let watchdog_thread = std::thread::Builder::new()
            .name("pii_ner::watchdog".into())
            .spawn(move || {
                let mut ticks: u32 = 0;
                loop {
                    if !matches!(
                        watchdog_rx.recv_timeout(WATCHDOG_INTERVAL),
                        Err(std::sync::mpsc::RecvTimeoutError::Timeout)
                    ) {
                        break;
                    }
                    ticks = ticks.wrapping_add(1);
                    if !watchdog_lock_path.exists() {
                        if let Err(e) = lock::write(&watchdog_lock_path, &lock) {
                            log::warn!("pii-ner watchdog failed to re-create the lock file: {e}");
                        }
                    }
                    if ticks.is_multiple_of(6) {
                        watchdog_relay.ensure_relay();
                    }
                }
            })?;

        let loader_state = Arc::clone(&state);
        std::thread::Builder::new()
            .name("pii_ner::load".into())
            .spawn(move || {
                let started = std::time::Instant::now();
                match loader() {
                    Ok(detector) => {
                        log::info!(
                            "PII NER detector ready: {} ({} ms)",
                            detector.description(),
                            started.elapsed().as_millis()
                        );
                        loader_state.set(DetectorState::Ready(detector));
                    }
                    Err(e) => {
                        log::error!("PII NER detector failed to load: {e}");
                        loader_state.set(DetectorState::Failed);
                    }
                }
            })?;

        Ok(Self {
            port,
            lock_path,
            shutdown_tx: Some(shutdown_tx),
            watchdog_stop: Some(watchdog_stop),
            server_thread: Some(server_thread),
            watchdog_thread: Some(watchdog_thread),
            relay: Some(relay),
            state,
        })
    }

    fn port(&self) -> u16 {
        self.port
    }

    fn stop(&mut self, disposition: LockDisposition) -> anyhow::Result<()> {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
        drop(self.watchdog_stop.take());
        self.state.inference.close();
        if let Some(h) = self.server_thread.take() {
            let _ = h.join();
        }
        if let Some(h) = self.watchdog_thread.take() {
            let _ = h.join();
        }
        drop(self.relay.take());
        let mut result = Ok(());
        if disposition == LockDisposition::Remove {
            result = match std::fs::remove_file(&self.lock_path) {
                Ok(()) => Ok(()),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
                Err(e) => Err(e).context("removing the pii-ner lock file"),
            };
        }
        result
    }
}

impl Drop for PiiNerService {
    fn drop(&mut self) {
        if let Err(e) = self.stop(LockDisposition::Keep) {
            log::warn!("pii-ner service stop on drop failed: {e}");
        }
    }
}

fn bind_listener(plan: BindPlan) -> anyhow::Result<std::net::TcpListener> {
    match plan {
        BindPlan::LockPortOnly(port) => bind_with_retry("pii-ner", Some(port)).inspect_err(|_| {
            log::error!(
                "PII NER detector not started: port {port} of the lock is taken by another program"
            );
        }),
        BindPlan::LockPortThenAny(port) => {
            bind_with_retry("pii-ner", Some(port)).or_else(|_| bind_with_retry("pii-ner", None))
        }
        BindPlan::AnyPort => bind_with_retry("pii-ner", None),
    }
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "test code")]
mod tests {
    use super::super::server::fake::FakeDetector;
    use super::super::server::SpanDetector;
    use super::*;
    use crate::mirror_relay::recorder::{calls_for_port, RelayOp};

    const DEAD_PID: u32 = u32::MAX - 7;

    fn fake_loader() -> Loader {
        Box::new(|| Ok(Arc::new(FakeDetector) as Arc<dyn SpanDetector>))
    }

    fn failing_loader() -> Loader {
        Box::new(|| Err("no model in this test".to_string()))
    }

    fn lock_path(dir: &Path) -> PathBuf {
        dir.join(consts::PII_NER_LOCK_FILE)
    }

    fn write_lock(dir: &Path, pid: u32, port: u16, token: &str) {
        let lock = LockFile::new(LockService::PiiNer, pid, port, token.to_string());
        lock::write(&lock_path(dir), &lock).unwrap();
    }

    fn read_lock(dir: &Path) -> LockFile {
        lock::read(&lock_path(dir), LockService::PiiNer).unwrap()
    }

    fn wait_until_loaded(service: &PiiNerService) {
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while matches!(
            *service.state.detector.read().unwrap(),
            DetectorState::Loading
        ) && std::time::Instant::now() < deadline
        {
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    #[serial_test::parallel(host_addressing)]
    fn start_writes_lock_and_token_then_stop_removes_the_lock() {
        let tmp = tempfile::tempdir().unwrap();
        let mut service =
            PiiNerService::start(tmp.path(), BindPlan::AnyPort, fake_loader()).unwrap();
        let lock = read_lock(tmp.path());
        assert_eq!(lock.port, service.port());
        assert_eq!(lock.pid, std::process::id());
        let token =
            std::fs::read_to_string(tmp.path().join(consts::PII_NER_AUTH_TOKEN_FILE)).unwrap();
        assert_eq!(lock.auth_token, token.trim());
        assert!(uuid::Uuid::parse_str(token.trim()).is_ok());
        assert!(crate::compose::live_pii_ner_service_in(tmp.path()).is_some());
        let port = service.port();
        assert_eq!(
            calls_for_port(port).last(),
            Some(&RelayOp::Ensure),
            "a started service ensures its relay"
        );

        wait_until_loaded(&service);
        assert!(
            service.state.ready().is_ok(),
            "loader result must be published"
        );

        service.stop(LockDisposition::Remove).unwrap();
        assert!(!lock_path(tmp.path()).exists());
        assert!(tmp.path().join(consts::PII_NER_AUTH_TOKEN_FILE).exists());
        let after_stop = calls_for_port(port);
        assert_eq!(
            after_stop.last(),
            Some(&RelayOp::Remove),
            "stop tears the relay down"
        );
        service.stop(LockDisposition::Remove).unwrap();
        assert_eq!(
            calls_for_port(port),
            after_stop,
            "a second stop touches no relay"
        );
    }

    #[test]
    #[serial_test::parallel(host_addressing)]
    fn ensure_starts_the_detector_only_for_a_demand_and_only_once() {
        let tmp = tempfile::tempdir().unwrap();
        let host = DetectorHost::default();

        host.ensure_in(tmp.path(), || Demand::None, fake_loader)
            .unwrap();
        assert_eq!(host.port(), None);
        assert!(!lock_path(tmp.path()).exists());

        host.ensure_in(tmp.path(), || Demand::Free, fake_loader)
            .unwrap();
        let port = host.port().unwrap();
        assert!(lock_path(tmp.path()).exists());

        host.ensure_in(tmp.path(), || Demand::Pinned, fake_loader)
            .unwrap();
        assert_eq!(host.port(), Some(port));
    }

    #[test]
    #[serial_test::parallel(host_addressing)]
    fn the_demand_is_not_evaluated_while_this_process_holds_the_detector() {
        let tmp = tempfile::tempdir().unwrap();
        let host = DetectorHost::default();
        host.ensure_in(tmp.path(), || Demand::Free, fake_loader)
            .unwrap();

        host.ensure_in(
            tmp.path(),
            || panic!("demand evaluated while holding the detector"),
            fake_loader,
        )
        .unwrap();
    }

    #[test]
    #[serial_test::parallel(host_addressing)]
    fn a_process_takes_over_the_port_and_token_of_a_dead_holder() {
        let tmp = tempfile::tempdir().unwrap();
        let mut first = PiiNerService::start(tmp.path(), BindPlan::AnyPort, fake_loader()).unwrap();
        let (port, token) = {
            let lock = read_lock(tmp.path());
            (lock.port, lock.auth_token)
        };
        first.stop(LockDisposition::Keep).unwrap();
        write_lock(tmp.path(), DEAD_PID, port, &token);

        let host = DetectorHost::default();
        host.ensure_in(tmp.path(), || Demand::Pinned, fake_loader)
            .unwrap();

        assert_eq!(host.port(), Some(port));
        let lock = read_lock(tmp.path());
        assert_eq!(lock.pid, std::process::id());
        assert_eq!(lock.auth_token, token);
    }

    #[test]
    #[serial_test::parallel(host_addressing)]
    fn a_live_holder_in_another_process_blocks_the_takeover() {
        let tmp = tempfile::tempdir().unwrap();
        write_lock(tmp.path(), std::process::id(), 50777, "tok");
        let host = DetectorHost::default();

        host.ensure_in(tmp.path(), || Demand::Free, fake_loader)
            .unwrap();

        assert_eq!(host.port(), None);
        assert_eq!(read_lock(tmp.path()).port, 50777);
    }

    #[test]
    #[serial_test::parallel(host_addressing)]
    fn a_pinned_takeover_does_not_move_to_another_port_when_the_lock_port_is_taken() {
        let tmp = tempfile::tempdir().unwrap();
        let occupied = bind_with_retry("test", None).unwrap();
        let busy_port = occupied.local_addr().unwrap().port();
        write_lock(tmp.path(), DEAD_PID, busy_port, "tok");
        let host = DetectorHost::default();

        let result = host.ensure_in(tmp.path(), || Demand::Pinned, fake_loader);

        assert!(result.is_err());
        assert_eq!(host.port(), None);
        assert_eq!(read_lock(tmp.path()).pid, DEAD_PID);
        assert_eq!(read_lock(tmp.path()).port, busy_port);
    }

    #[test]
    #[serial_test::parallel(host_addressing)]
    fn a_free_takeover_moves_to_another_port_when_the_lock_port_is_taken() {
        let tmp = tempfile::tempdir().unwrap();
        let occupied = bind_with_retry("test", None).unwrap();
        let busy_port = occupied.local_addr().unwrap().port();
        write_lock(tmp.path(), DEAD_PID, busy_port, "tok");
        let host = DetectorHost::default();

        host.ensure_in(tmp.path(), || Demand::Free, fake_loader)
            .unwrap();

        let port = host.port().unwrap();
        assert_ne!(port, busy_port);
        assert_eq!(read_lock(tmp.path()).port, port);
    }

    #[test]
    #[serial_test::parallel(host_addressing)]
    fn of_several_processes_starting_at_once_exactly_one_serves() {
        let tmp = tempfile::tempdir().unwrap();
        let barrier = Arc::new(std::sync::Barrier::new(4));
        let hosts: Vec<Arc<DetectorHost>> =
            (0..4).map(|_| Arc::new(DetectorHost::default())).collect();
        let handles: Vec<_> = hosts
            .iter()
            .map(|host| {
                let host = Arc::clone(host);
                let barrier = Arc::clone(&barrier);
                let dir = tmp.path().to_path_buf();
                std::thread::spawn(move || {
                    barrier.wait();
                    host.ensure_in(&dir, || Demand::Free, fake_loader).unwrap();
                })
            })
            .collect();
        for handle in handles {
            handle.join().unwrap();
        }

        let serving = hosts.iter().filter(|host| host.port().is_some()).count();
        assert_eq!(serving, 1);
    }

    #[test]
    #[serial_test::parallel(host_addressing)]
    fn stop_removes_the_lock_and_release_at_exit_keeps_it_for_the_next_holder() {
        let tmp = tempfile::tempdir().unwrap();
        let host = DetectorHost::default();
        host.ensure_in(tmp.path(), || Demand::Free, fake_loader)
            .unwrap();
        let port = host.port().unwrap();

        host.release_at_exit();
        assert_eq!(host.port(), None);
        assert_eq!(read_lock(tmp.path()).port, port);

        host.ensure_in(tmp.path(), || Demand::Free, fake_loader)
            .unwrap();
        assert_eq!(
            host.port(),
            None,
            "the lock of this live process still stands"
        );
        write_lock(tmp.path(), DEAD_PID, port, "tok");
        host.ensure_in(tmp.path(), || Demand::Free, fake_loader)
            .unwrap();
        assert_eq!(host.port(), Some(port));

        host.stop();
        assert_eq!(host.port(), None);
        assert!(!lock_path(tmp.path()).exists());
    }

    #[test]
    #[serial_test::parallel(host_addressing)]
    fn restart_reuses_the_persistent_token_and_the_port_of_the_lock() {
        let tmp = tempfile::tempdir().unwrap();
        let first = DetectorHost::default();
        first
            .ensure_in(tmp.path(), || Demand::Free, failing_loader)
            .unwrap();
        let (port, token) = {
            let lock = read_lock(tmp.path());
            (lock.port, lock.auth_token)
        };
        first.stop();
        write_lock(tmp.path(), DEAD_PID, port, &token);

        let second = DetectorHost::default();
        second
            .ensure_in(tmp.path(), || Demand::Pinned, failing_loader)
            .unwrap();

        assert_eq!(second.port(), Some(port));
        assert_eq!(read_lock(tmp.path()).auth_token, token);
        let slot = second.slot();
        let service = slot.as_ref().unwrap();
        wait_until_loaded(service);
        assert_eq!(
            service.state.ready().map(|_| ()).unwrap_err(),
            "PII detector failed to load"
        );
    }
}

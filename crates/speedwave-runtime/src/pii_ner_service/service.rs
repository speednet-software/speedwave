use std::net::{TcpStream, ToSocketAddrs};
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
const PROBE_TIMEOUT: Duration = Duration::from_millis(500);

#[derive(Clone, Copy, PartialEq, Eq)]
enum LockDisposition {
    Remove,
    Keep,
}

struct PiiNerService {
    port: u16,
    lock_path: PathBuf,
    shutdown_tx: Option<broadcast::Sender<()>>,
    watchdog_stop: Option<std::sync::mpsc::Sender<()>>,
    server_thread: Option<JoinHandle<()>>,
    watchdog_thread: Option<JoinHandle<()>>,
    relay: Option<Arc<RelayedPort>>,
    state: Arc<ServiceState>,
}

/// The detector this process serves.
pub struct DetectorHost {
    slot: Mutex<Option<PiiNerService>>,
    firewall: fn(),
}

impl DetectorHost {
    /// A host that ensures the Windows firewall rule before it binds.
    pub fn with_firewall_rule() -> Self {
        Self::new(crate::firewall::ensure_firewall_rule)
    }

    /// A host that never creates the Windows firewall rule.
    pub fn without_firewall_rule() -> Self {
        Self::new(skip_firewall_rule)
    }

    /// Starts the detector here when needed and nobody serves it.
    pub fn ensure(&self, demand: impl FnOnce() -> Demand) -> anyhow::Result<()> {
        self.ensure_in(consts::data_dir(), demand, production_loader)
    }

    /// Reads the detector's state without starting or stopping anything.
    pub fn status(&self) -> super::status::DetectorStatus {
        let held_here = self
            .slot()
            .as_ref()
            .map(|service| (service.port(), service.state.run()));
        super::status::detector_status_in(consts::data_dir(), held_here, &|pid, port| {
            crate::host_mcp_process::is_pid_alive(pid) && accepts_connections(port)
        })
    }

    /// Stops the detector and removes its lock.
    pub fn stop(&self) {
        self.stop_with(LockDisposition::Remove);
    }

    /// Stops the detector and keeps its lock.
    pub fn release_at_exit(&self) {
        self.stop_with(LockDisposition::Keep);
    }

    fn new(firewall: fn()) -> Self {
        Self {
            slot: Mutex::new(None),
            firewall,
        }
    }

    fn ensure_in(
        &self,
        data_dir: &Path,
        demand: impl FnOnce() -> Demand,
        loader: fn() -> Loader,
    ) -> anyhow::Result<()> {
        let mut slot = self.slot();
        let held_here = slot.is_some();
        let live_elsewhere = !held_here && served_by_another_process(data_dir);
        let mut result = Ok(());
        if holder_missing(held_here, live_elsewhere) {
            result = start_exclusive(data_dir, demand(), self.firewall, loader).map(|started| {
                *slot = started;
            });
        }
        result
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
    firewall: fn(),
    loader: fn() -> Loader,
) -> anyhow::Result<Option<PiiNerService>> {
    speedwave_fs::with_file_lock_in(&data_dir.join(START_LOCK_FILE), || {
        let lock_path = data_dir.join(consts::PII_NER_LOCK_FILE);
        let lock_port = lock::read(&lock_path, LockService::PiiNer).map(|l| l.port);
        let plan = bind_plan(demand, lock_port);
        let mut started = None;
        if !served_by_another_process(data_dir) {
            if let Some(plan) = plan {
                let service = PiiNerService::start(data_dir, plan, firewall, loader())?;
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

fn served_by_another_process(data_dir: &Path) -> bool {
    crate::compose::live_pii_ner_service_in(data_dir)
        .is_some_and(|live| accepts_connections(live.port))
}

fn accepts_connections(port: u16) -> bool {
    let resolved = crate::compose::host_bind_address()
        .ok()
        .and_then(|address| (address.as_str(), port).to_socket_addrs().ok()?.next());
    resolved.is_none_or(|socket| TcpStream::connect_timeout(&socket, PROBE_TIMEOUT).is_ok())
}

fn skip_firewall_rule() {
    if cfg!(windows) {
        log::info!(
            "the Windows firewall rule is not created from the CLI; containers reach the \
             PII NER detector only while the rule made by the Desktop app exists"
        );
    }
}

impl PiiNerService {
    fn start(
        data_dir: &Path,
        plan: BindPlan,
        firewall: fn(),
        loader: Loader,
    ) -> anyhow::Result<Self> {
        firewall();
        let lock_path = data_dir.join(consts::PII_NER_LOCK_FILE);
        let listener = bind_listener(plan)?;
        let port = listener.local_addr()?.port();
        let token =
            load_or_create_persistent_token(Some(&data_dir.join(consts::PII_NER_AUTH_TOKEN_FILE)))?;
        let state = ServiceState::new(DetectorState::Loading, token.clone());

        let (shutdown_tx, _) = broadcast::channel(1);
        let (ready_tx, ready_rx) = std::sync::mpsc::channel();
        let router = build_router(Arc::clone(&state), MAX_BODY_BYTES);
        let server_shutdown = shutdown_tx.subscribe();
        let mut server_thread = Some(
            std::thread::Builder::new()
                .name("pii_ner::serve".into())
                .spawn(move || run_server(listener, router, server_shutdown, ready_tx))?,
        );
        ready_rx
            .recv_timeout(Duration::from_secs(2))
            .map_err(|e| anyhow::anyhow!("PII NER detector server ready signal timed out: {e}"))?
            .map_err(|e| anyhow::anyhow!("PII NER detector server failed to start: {e}"))?;

        let relay = Arc::new(RelayedPort::new(port));
        let lock = LockFile::new(LockService::PiiNer, std::process::id(), port, token);
        lock::write(&lock_path, &lock)
            .inspect_err(|_| {
                let _ = shutdown_tx.send(());
                if let Some(handle) = server_thread.take() {
                    let _ = handle.join();
                }
            })
            .context("writing the pii-ner lock; service rolled back")?;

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
            server_thread,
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

fn run_server(
    listener: std::net::TcpListener,
    router: axum::Router,
    shutdown: broadcast::Receiver<()>,
    ready_tx: std::sync::mpsc::Sender<Result<(), String>>,
) {
    let outcome = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| format!("tokio runtime: {e}"))
        .and_then(|rt| rt.block_on(serve(listener, router, shutdown, &ready_tx)));
    if let Err(e) = outcome {
        let _ = ready_tx.send(Err(e));
    }
}

async fn serve(
    listener: std::net::TcpListener,
    router: axum::Router,
    mut shutdown: broadcast::Receiver<()>,
    ready_tx: &std::sync::mpsc::Sender<Result<(), String>>,
) -> Result<(), String> {
    listener.set_nonblocking(true).ok();
    let listener = tokio::net::TcpListener::from_std(listener)
        .map_err(|e| format!("TcpListener::from_std: {e}"))?;
    let _ = ready_tx.send(Ok(()));
    let serving = axum::serve(listener, router).with_graceful_shutdown(async move {
        let _ = shutdown.recv().await;
    });
    if let Err(e) = serving.await {
        log::error!("PII NER detector server stopped with an error: {e}");
    }
    Ok(())
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "test code")]
mod tests {
    use super::super::server::SpanDetector;
    use super::super::test_support::FakeDetector;
    use super::*;
    use crate::mirror_relay::recorder::{calls_for_port, RelayOp};

    const DEAD_PID: u32 = u32::MAX - 7;

    fn test_host() -> DetectorHost {
        DetectorHost::new(|| ())
    }

    fn host_port(host: &DetectorHost) -> Option<u16> {
        host.slot().as_ref().map(PiiNerService::port)
    }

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

    fn detect_over_http(dir: &Path, port: u16) -> (u16, String) {
        use std::io::{Read, Write};
        let token = read_lock(dir).auth_token;
        let address = crate::compose::host_bind_address().unwrap();
        let body = r#"{"texts":["Jan Kowalski"]}"#;
        let mut stream = TcpStream::connect((address.as_str(), port)).unwrap();
        write!(
            stream,
            "POST /v1/detect HTTP/1.1\r\nHost: detector\r\nConnection: close\r\n{}: {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
            consts::PII_NER_AUTH_HEADER,
            body.len()
        )
        .unwrap();
        let mut raw = String::new();
        stream.read_to_string(&mut raw).unwrap();
        let status = raw.split_whitespace().nth(1).unwrap().parse().unwrap();
        (status, raw)
    }

    fn answer_after_loading(dir: &Path, port: u16) -> (u16, String) {
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        let mut answer = detect_over_http(dir, port);
        while answer.1.contains("still loading") && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
            answer = detect_over_http(dir, port);
        }
        answer
    }

    #[test]
    #[serial_test::parallel(host_addressing)]
    fn start_writes_lock_and_token_then_stop_removes_the_lock() {
        let tmp = tempfile::tempdir().unwrap();
        let mut service =
            PiiNerService::start(tmp.path(), BindPlan::AnyPort, || (), fake_loader()).unwrap();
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

        let (status, _) = answer_after_loading(tmp.path(), port);
        assert_eq!(status, 200, "loader result must be published");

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
        let host = test_host();

        host.ensure_in(tmp.path(), || Demand::None, fake_loader)
            .unwrap();
        assert_eq!(host_port(&host), None);
        assert!(!lock_path(tmp.path()).exists());

        host.ensure_in(tmp.path(), || Demand::Free, fake_loader)
            .unwrap();
        let port = host_port(&host).unwrap();
        assert!(lock_path(tmp.path()).exists());

        host.ensure_in(tmp.path(), || Demand::Pinned, fake_loader)
            .unwrap();
        assert_eq!(host_port(&host), Some(port));
    }

    #[test]
    #[serial_test::parallel(host_addressing)]
    fn the_demand_is_not_evaluated_while_this_process_holds_the_detector() {
        let tmp = tempfile::tempdir().unwrap();
        let host = test_host();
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
        let mut first =
            PiiNerService::start(tmp.path(), BindPlan::AnyPort, || (), fake_loader()).unwrap();
        let (port, token) = {
            let lock = read_lock(tmp.path());
            (lock.port, lock.auth_token)
        };
        first.stop(LockDisposition::Keep).unwrap();
        write_lock(tmp.path(), DEAD_PID, port, &token);

        let host = test_host();
        host.ensure_in(tmp.path(), || Demand::Pinned, fake_loader)
            .unwrap();

        assert_eq!(host_port(&host), Some(port));
        let lock = read_lock(tmp.path());
        assert_eq!(lock.pid, std::process::id());
        assert_eq!(lock.auth_token, token);
    }

    #[test]
    #[serial_test::parallel(host_addressing)]
    fn a_live_holder_in_another_process_blocks_the_takeover() {
        let tmp = tempfile::tempdir().unwrap();
        let serving = bind_with_retry("test", None).unwrap();
        let port = serving.local_addr().unwrap().port();
        write_lock(tmp.path(), std::process::id(), port, "tok");
        let host = test_host();

        host.ensure_in(tmp.path(), || Demand::Free, fake_loader)
            .unwrap();

        assert_eq!(host_port(&host), None);
        assert_eq!(read_lock(tmp.path()).port, port);
    }

    #[test]
    #[serial_test::parallel(host_addressing)]
    fn a_lock_whose_pid_lives_on_but_whose_port_is_silent_is_taken_over() {
        let tmp = tempfile::tempdir().unwrap();
        let silent = bind_with_retry("test", None).unwrap();
        let port = silent.local_addr().unwrap().port();
        drop(silent);
        write_lock(tmp.path(), std::process::id(), port, "tok");
        let host = test_host();

        host.ensure_in(tmp.path(), || Demand::Pinned, fake_loader)
            .unwrap();

        assert_eq!(host_port(&host), Some(port));
    }

    struct FailingAddressing;

    impl crate::compose::HostAddressingComputer for FailingAddressing {
        fn compute(&self) -> anyhow::Result<crate::compose::HostAddressing> {
            anyhow::bail!("no address in this test")
        }
    }

    #[test]
    #[serial_test::serial(host_addressing)]
    fn a_lock_is_honoured_while_the_host_address_cannot_be_resolved() {
        let tmp = tempfile::tempdir().unwrap();
        let silent = bind_with_retry("test", None).unwrap();
        let port = silent.local_addr().unwrap().port();
        drop(silent);
        write_lock(tmp.path(), std::process::id(), port, "tok");
        let _unresolvable = crate::compose::pin_addressing_computer(FailingAddressing);
        let host = test_host();

        host.ensure_in(tmp.path(), || Demand::Free, fake_loader)
            .unwrap();

        assert_eq!(host_port(&host), None);
        assert_eq!(read_lock(tmp.path()).port, port);
    }

    #[test]
    #[serial_test::parallel(host_addressing)]
    fn the_firewall_hook_runs_once_per_start_and_not_for_a_process_that_does_not_start() {
        static CALLS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let tmp = tempfile::tempdir().unwrap();
        let host = DetectorHost::new(|| {
            CALLS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        });

        host.ensure_in(tmp.path(), || Demand::None, fake_loader)
            .unwrap();
        assert_eq!(CALLS.load(std::sync::atomic::Ordering::SeqCst), 0);
        host.ensure_in(tmp.path(), || Demand::Free, fake_loader)
            .unwrap();
        host.ensure_in(tmp.path(), || Demand::Free, fake_loader)
            .unwrap();
        assert_eq!(CALLS.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    #[test]
    #[serial_test::parallel(host_addressing)]
    fn a_pinned_takeover_does_not_move_to_another_port_when_the_lock_port_is_taken() {
        let tmp = tempfile::tempdir().unwrap();
        let occupied = bind_with_retry("test", None).unwrap();
        let busy_port = occupied.local_addr().unwrap().port();
        write_lock(tmp.path(), DEAD_PID, busy_port, "tok");
        let host = test_host();

        let result = host.ensure_in(tmp.path(), || Demand::Pinned, fake_loader);

        assert!(result.is_err());
        assert_eq!(host_port(&host), None);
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
        let host = test_host();

        host.ensure_in(tmp.path(), || Demand::Free, fake_loader)
            .unwrap();

        let port = host_port(&host).unwrap();
        assert_ne!(port, busy_port);
        assert_eq!(read_lock(tmp.path()).port, port);
    }

    #[test]
    #[serial_test::parallel(host_addressing)]
    fn of_several_processes_starting_at_once_exactly_one_serves() {
        let tmp = tempfile::tempdir().unwrap();
        let barrier = Arc::new(std::sync::Barrier::new(4));
        let hosts: Vec<Arc<DetectorHost>> = (0..4).map(|_| Arc::new(test_host())).collect();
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

        let serving = hosts
            .iter()
            .filter(|host| host_port(host).is_some())
            .count();
        assert_eq!(serving, 1);
    }

    #[test]
    #[serial_test::parallel(host_addressing)]
    fn stop_removes_the_lock_and_release_at_exit_keeps_it_for_the_next_holder() {
        let tmp = tempfile::tempdir().unwrap();
        let host = test_host();
        host.ensure_in(tmp.path(), || Demand::Free, fake_loader)
            .unwrap();
        let port = host_port(&host).unwrap();

        host.release_at_exit();
        assert_eq!(host_port(&host), None);
        assert_eq!(read_lock(tmp.path()).port, port);

        host.ensure_in(tmp.path(), || Demand::Free, fake_loader)
            .unwrap();
        assert_eq!(
            host_port(&host),
            Some(port),
            "a lock of this process that nobody answers on is taken over"
        );

        host.stop();
        assert_eq!(host_port(&host), None);
        assert!(!lock_path(tmp.path()).exists());
    }

    #[test]
    #[serial_test::parallel(host_addressing)]
    fn restart_reuses_the_persistent_token_and_the_port_of_the_lock() {
        let tmp = tempfile::tempdir().unwrap();
        let first = test_host();
        first
            .ensure_in(tmp.path(), || Demand::Free, failing_loader)
            .unwrap();
        let (port, token) = {
            let lock = read_lock(tmp.path());
            (lock.port, lock.auth_token)
        };
        first.stop();
        write_lock(tmp.path(), DEAD_PID, port, &token);

        let second = test_host();
        second
            .ensure_in(tmp.path(), || Demand::Pinned, failing_loader)
            .unwrap();

        assert_eq!(host_port(&second), Some(port));
        assert_eq!(read_lock(tmp.path()).auth_token, token);
        let (status, raw) = answer_after_loading(tmp.path(), port);
        assert_eq!(status, 503);
        assert!(raw.contains("PII detector failed to load"), "{raw}");
    }
}

use speedwave_runtime::api::host_mcp_process::{HostMcpProcess, WorkerSpec};

pub fn ensure_relay_for_port(bind_port: u16) {
    #[cfg(test)]
    recorder::record(recorder::RelayOp::Ensure, bind_port);
    #[cfg(not(test))]
    speedwave_runtime::api::mirror_relay::ensure_relay_for_port(bind_port);
}

pub fn remove_relay_for_port(bind_port: u16) {
    #[cfg(test)]
    recorder::record(recorder::RelayOp::Remove, bind_port);
    #[cfg(not(test))]
    speedwave_runtime::api::mirror_relay::remove_relay_for_port(bind_port);
}

pub fn remove_relay_for_port_async(bind_port: u16) {
    #[cfg(test)]
    recorder::record(recorder::RelayOp::RemoveAsync, bind_port);
    #[cfg(not(test))]
    speedwave_runtime::api::mirror_relay::remove_relay_for_port_async(bind_port);
}

pub(crate) trait RelayWorkerInner {
    fn port(&self) -> u16;
    fn is_alive(&self) -> bool;
    fn stop(&mut self) -> anyhow::Result<()>;
    fn cleanup_files(&self);
    fn respawn(&mut self) -> anyhow::Result<u16>;
}

impl<S: WorkerSpec + Clone> RelayWorkerInner for HostMcpProcess<S> {
    fn port(&self) -> u16 {
        HostMcpProcess::port(self)
    }
    fn is_alive(&self) -> bool {
        HostMcpProcess::is_alive(self)
    }
    fn stop(&mut self) -> anyhow::Result<()> {
        HostMcpProcess::stop(self)
    }
    fn cleanup_files(&self) {
        HostMcpProcess::cleanup_files(self)
    }
    fn respawn(&mut self) -> anyhow::Result<u16> {
        HostMcpProcess::respawn(self)
    }
}

pub(crate) struct RelayedWorker<I: RelayWorkerInner> {
    inner: I,
}

impl<I: RelayWorkerInner> RelayedWorker<I> {
    pub(crate) fn new(inner: I) -> Self {
        ensure_relay_for_port(inner.port());
        Self { inner }
    }

    pub(crate) fn port(&self) -> u16 {
        self.inner.port()
    }

    fn ensure_relay(&self) {
        ensure_relay_for_port(self.inner.port());
    }

    pub(crate) fn is_alive(&self) -> bool {
        let alive = self.inner.is_alive();
        if alive {
            self.ensure_relay();
        }
        alive
    }

    pub(crate) fn stop(&mut self) -> anyhow::Result<()> {
        let result = self.inner.stop();
        remove_relay_for_port(self.inner.port());
        result
    }

    pub(crate) fn cleanup_files(&self) {
        self.inner.cleanup_files();
    }

    pub(crate) fn respawn(&mut self) -> anyhow::Result<u16> {
        let old_port = self.inner.port();
        let new_port = self.inner.respawn()?;
        if old_port != new_port {
            remove_relay_for_port_async(old_port);
        }
        ensure_relay_for_port(new_port);
        Ok(new_port)
    }
}

#[cfg(test)]
pub(crate) mod recorder {
    use std::sync::Mutex;

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub(crate) enum RelayOp {
        Ensure,
        Remove,
        RemoveAsync,
    }

    static CALLS: Mutex<Vec<(RelayOp, u16)>> = Mutex::new(Vec::new());

    pub(super) fn record(op: RelayOp, port: u16) {
        CALLS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push((op, port));
    }

    pub(crate) fn calls_for_port(port: u16) -> Vec<RelayOp> {
        CALLS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .filter(|(_, p)| *p == port)
            .map(|(op, _)| *op)
            .collect()
    }
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "test assertions may unwrap freely")]
mod tests {
    use super::recorder::{calls_for_port, RelayOp};
    use super::{RelayWorkerInner, RelayedWorker};
    use std::cell::Cell;
    use std::rc::Rc;

    struct FakeInner {
        port: u16,
        alive: bool,
        next_respawn: Result<u16, &'static str>,
        stopped: Rc<Cell<bool>>,
        cleaned: Rc<Cell<bool>>,
    }

    impl FakeInner {
        fn new(port: u16) -> Self {
            Self {
                port,
                alive: true,
                next_respawn: Err("no respawn scripted"),
                stopped: Rc::new(Cell::new(false)),
                cleaned: Rc::new(Cell::new(false)),
            }
        }
    }

    impl RelayWorkerInner for FakeInner {
        fn port(&self) -> u16 {
            self.port
        }
        fn is_alive(&self) -> bool {
            self.alive
        }
        fn stop(&mut self) -> anyhow::Result<()> {
            self.stopped.set(true);
            Ok(())
        }
        fn cleanup_files(&self) {
            self.cleaned.set(true);
        }
        fn respawn(&mut self) -> anyhow::Result<u16> {
            match self.next_respawn {
                Ok(p) => {
                    self.port = p;
                    self.alive = true;
                    Ok(p)
                }
                Err(e) => Err(anyhow::anyhow!(e)),
            }
        }
    }

    #[test]
    fn relayed_worker_drives_the_full_relay_lifecycle() {
        let mut inner = FakeInner::new(1001);
        inner.next_respawn = Ok(1002);
        let stopped = inner.stopped.clone();
        let mut worker = RelayedWorker::new(inner);
        assert_eq!(
            calls_for_port(1001),
            vec![RelayOp::Ensure],
            "spawn must ensure the relay"
        );

        assert!(worker.is_alive());
        assert_eq!(
            calls_for_port(1001),
            vec![RelayOp::Ensure, RelayOp::Ensure],
            "a live probe must re-ensure the relay (watchdog self-heal)"
        );

        worker.inner.alive = false;
        assert!(!worker.is_alive());
        assert_eq!(
            calls_for_port(1001).len(),
            2,
            "a dead probe must not re-ensure"
        );

        assert_eq!(worker.respawn().unwrap(), 1002);
        assert_eq!(
            calls_for_port(1001),
            vec![RelayOp::Ensure, RelayOp::Ensure, RelayOp::RemoveAsync]
        );
        assert_eq!(calls_for_port(1002), vec![RelayOp::Ensure]);

        worker.inner.next_respawn = Ok(1002);
        worker.respawn().unwrap();
        assert_eq!(
            calls_for_port(1002),
            vec![RelayOp::Ensure, RelayOp::Ensure],
            "a port-reusing respawn must only re-ensure"
        );

        worker.inner.next_respawn = Err("spawn failed");
        assert!(worker.respawn().is_err());
        assert_eq!(calls_for_port(1002).len(), 2);

        worker.stop().unwrap();
        assert!(stopped.get(), "stop must stop the inner worker");
        assert_eq!(
            calls_for_port(1002),
            vec![RelayOp::Ensure, RelayOp::Ensure, RelayOp::Remove]
        );
    }
}

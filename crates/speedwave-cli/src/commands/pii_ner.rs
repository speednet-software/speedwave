use std::sync::Arc;

use speedwave_runtime::api::pii_ner_service::{
    demand_for_attach, demand_for_start, project_wants_ner, Demand, DetectorHost, Guardian,
};
use speedwave_runtime::api::runtime::{detect_runtime, LockedRuntime};
use speedwave_runtime::api::settings::apply_managed_change;

use crate::project_command::ProjectContext;
use crate::redact_err;

pub(super) struct SessionDetector {
    host: Arc<DetectorHost>,
    guardian: Option<Guardian>,
}

fn managed_change_check(project: String) -> impl FnMut() + Send + 'static {
    let mut last_failure: Option<String> = None;
    move || {
        let rt = detect_runtime();
        let failure = apply_managed_change(&rt, &project, None)
            .err()
            .map(|e| redact_err(&e));
        if failure != last_failure {
            if let Some(reason) = &failure {
                log::warn!("organization change could not be applied: {reason}");
            }
            last_failure = failure;
        }
    }
}

impl SessionDetector {
    pub(super) fn ensure_for_start(project: &ProjectContext, runtime: &LockedRuntime) -> Self {
        Self::ensure_with(project, || demand_for_start(runtime, &project.name))
    }

    pub(super) fn ensure_for_attach(project: &ProjectContext, runtime: &LockedRuntime) -> Self {
        Self::ensure_with(project, || demand_for_attach(runtime, &project.name))
    }

    fn ensure_with(project: &ProjectContext, demand: impl FnOnce() -> Demand) -> Self {
        let host = Arc::new(DetectorHost::without_firewall_rule());
        let wants_ner = project_wants_ner(&project.name);
        if wants_ner {
            if let Err(e) = host.ensure(demand) {
                err!(
                    "Warning: the PII NER detector could not start: {}",
                    redact_err(&e)
                );
            }
        }
        let watched = wants_ner.then(|| Arc::clone(&host));
        let guardian = Guardian::watch_session(watched, managed_change_check(project.name.clone()))
            .inspect_err(|e| log::warn!("session guardian did not start: {e}"))
            .ok();
        Self { host, guardian }
    }

    pub(super) fn release_at_exit(&mut self) {
        let host = &self.host;
        stop_guardian_then(&mut self.guardian, || host.release_at_exit());
    }
}

impl Drop for SessionDetector {
    fn drop(&mut self) {
        self.release_at_exit();
    }
}

fn stop_guardian_then<G>(guardian: &mut Option<G>, release: impl FnOnce()) {
    drop(guardian.take());
    release();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;

    struct Recorder(Rc<RefCell<Vec<&'static str>>>);

    impl Drop for Recorder {
        fn drop(&mut self) {
            self.0.borrow_mut().push("guardian stopped");
        }
    }

    #[test]
    fn the_guardian_is_stopped_before_the_host_is_released() {
        let events = Rc::new(RefCell::new(Vec::new()));
        let mut guardian = Some(Recorder(Rc::clone(&events)));
        let released = Rc::clone(&events);

        stop_guardian_then(&mut guardian, || {
            released.borrow_mut().push("host released")
        });

        assert_eq!(*events.borrow(), ["guardian stopped", "host released"]);
        assert!(guardian.is_none());
    }

    #[test]
    fn a_second_release_has_no_guardian_left_to_stop() {
        let events = Rc::new(RefCell::new(Vec::new()));
        let mut guardian = Some(Recorder(Rc::clone(&events)));

        stop_guardian_then(&mut guardian, || {});
        stop_guardian_then(&mut guardian, || {});

        assert_eq!(*events.borrow(), ["guardian stopped"]);
    }
}

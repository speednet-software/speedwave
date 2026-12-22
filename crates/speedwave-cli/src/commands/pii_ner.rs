use std::sync::Arc;

use speedwave_runtime::api::pii_ner_service::{
    demand_for_start, project_wants_ner, DetectorHost, Guardian,
};
use speedwave_runtime::api::runtime::LockedRuntime;

use crate::project_command::ProjectContext;
use crate::redact_err;

pub(super) struct SessionDetector {
    host: Arc<DetectorHost>,
    guardian: Option<Guardian>,
}

impl SessionDetector {
    pub(super) fn ensure(project: &ProjectContext, runtime: &LockedRuntime) -> Self {
        let host = Arc::new(DetectorHost::without_firewall_rule());
        let mut guardian = None;
        if project_wants_ner(&project.user_config, &project.name) {
            if let Err(e) = host.ensure(|| demand_for_start(runtime, &project.name)) {
                err!(
                    "Warning: the PII NER detector could not start: {}",
                    redact_err(&e)
                );
            }
            guardian = Guardian::watch_running_stacks(Arc::clone(&host))
                .inspect_err(|e| log::warn!("PII NER detector guardian did not start: {e}"))
                .ok();
        }
        Self { host, guardian }
    }

    pub(super) fn release_at_exit(&self) {
        self.host.release_at_exit();
    }
}

impl Drop for SessionDetector {
    fn drop(&mut self) {
        drop(self.guardian.take());
        self.release_at_exit();
    }
}

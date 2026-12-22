use std::sync::{Arc, OnceLock};

use speedwave_runtime::api::pii_ner_service::{
    demand_for_start, project_wants_ner, DetectorHost, Guardian,
};

static DETECTOR: OnceLock<Arc<DetectorHost>> = OnceLock::new();
static GUARDIAN: OnceLock<Guardian> = OnceLock::new();

pub(crate) fn start_guardian(host: Arc<DetectorHost>) {
    let _ = DETECTOR.set(Arc::clone(&host));
    match Guardian::watch_running_stacks(host) {
        Ok(guardian) => {
            let _ = GUARDIAN.set(guardian);
        }
        Err(e) => log::error!("PII NER detector guardian did not start: {e}"),
    }
}

pub(crate) fn ensure_for_start(project: &str) {
    if let Some(host) = DETECTOR.get() {
        let wanted = speedwave_runtime::api::config::load_user_config()
            .is_ok_and(|config| project_wants_ner(&config, project));
        if wanted {
            let runtime = speedwave_runtime::api::runtime::detect_runtime();
            if let Err(e) = host.ensure(|| demand_for_start(&runtime, project)) {
                log::error!("PII NER detector not available for '{project}': {e:#}");
            }
        }
    }
}

pub(crate) fn stop_service() {
    if let Some(host) = DETECTOR.get() {
        host.stop();
    }
}

use std::sync::{Arc, Mutex, OnceLock};

use speedwave_runtime::api::pii_ner_service::{
    demand_for_attach, demand_for_start, project_wants_ner, Demand, DetectorHost, DetectorStatus,
    Guardian,
};

static DETECTOR: OnceLock<Arc<DetectorHost>> = OnceLock::new();
static GUARDIAN: Mutex<Option<Guardian>> = Mutex::new(None);

pub(crate) fn start_guardian(host: Arc<DetectorHost>) {
    let _ = DETECTOR.set(Arc::clone(&host));
    match Guardian::watch_running_stacks(host) {
        Ok(guardian) => {
            *GUARDIAN
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(guardian);
        }
        Err(e) => log::error!("PII NER detector guardian did not start: {e}"),
    }
}

pub(crate) fn ensure_for_start(project: &str) {
    ensure_with(project, demand_for_start);
}

pub(crate) fn ensure_for_attach(project: &str) {
    ensure_with(project, demand_for_attach);
}

fn ensure_with(
    project: &str,
    demand: impl Fn(&speedwave_runtime::api::runtime::LockedRuntime, &str) -> Demand,
) {
    if let Some(host) = DETECTOR.get() {
        let wanted = speedwave_runtime::api::config::load_user_config()
            .is_ok_and(|config| project_wants_ner(&config, project));
        if wanted {
            let runtime = speedwave_runtime::api::runtime::detect_runtime();
            if let Err(e) = host.ensure(|| demand(&runtime, project)) {
                log::error!("PII NER detector not available for '{project}': {e:#}");
            }
        }
    }
}

pub(crate) fn status() -> DetectorStatus {
    match DETECTOR.get() {
        Some(host) => host.status(),
        None => DetectorHost::without_firewall_rule().status(),
    }
}

pub(crate) fn stop_guardian() {
    drop(
        GUARDIAN
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take(),
    );
}

pub(crate) fn stop_service() {
    if let Some(host) = DETECTOR.get() {
        host.stop();
    }
}

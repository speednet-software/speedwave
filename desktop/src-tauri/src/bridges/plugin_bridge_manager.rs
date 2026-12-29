use std::sync::{Arc, OnceLock};

use speedwave_runtime::api::config::ResolvedIntegrationsConfig;
use speedwave_runtime::api::plugin::{self, HostBridgeManifest, PluginManifest};
use speedwave_runtime::api::project;
use tauri::{AppHandle, Emitter};

use crate::bridges::plugin_bridge_registry::{
    PluginBridgeKey, PluginBridges, StopCounts, TakenBridge,
};
use crate::bridges::plugin_host_bridge::{PluginBridgeEvent, PluginHostBridge};
use crate::reconcile::{global_plugin_bridges, SharedPluginBridges};

type EventSink = Arc<dyn Fn(serde_json::Value) + Send + Sync + 'static>;

static APP_HANDLE: OnceLock<AppHandle> = OnceLock::new();

struct WantedBridge {
    slug: String,
    manifest: HostBridgeManifest,
}

pub(crate) fn remember_app_handle(app_handle: &AppHandle) {
    let _ = APP_HANDLE.set(app_handle.clone());
}

pub(crate) fn ensure_for_stack_start(project: &str) {
    match APP_HANDLE.get() {
        Some(app_handle) => ensure_for_project(project, app_handle),
        None => log::warn!("plugin bridges of project '{project}' not started: no app handle"),
    }
}

pub(crate) fn stop_one(project: &str, slug: &str) {
    stop_taken(|bridges| {
        bridges
            .take_pair(&PluginBridgeKey::new(project, slug))
            .into_iter()
            .collect()
    });
}

pub(crate) fn stop_for_project(project: &str) {
    stop_taken(|bridges| bridges.take_project(project));
}

pub(crate) fn stop_for(slug: &str) {
    stop_taken(|bridges| bridges.take_plugin(slug));
}

pub(crate) fn stop_all() {
    stop_taken(PluginBridges::take_all);
}

fn ensure_for_project(project: &str, app_handle: &AppHandle) {
    let handle = app_handle.clone();
    let sink: EventSink = Arc::new(move |payload| {
        let _ = handle.emit("plugin_bridge_event", payload);
    });
    match global_plugin_bridges() {
        Some(registry) => {
            let seen = stops_of(registry);
            let wanted = wanted_bridges_of_project(project);
            ensure_pairs(project, &wanted, registry, &seen, &sink);
        }
        None => log::warn!("plugin bridges of project '{project}': not started, no registry"),
    }
}

fn stops_of(registry: &SharedPluginBridges) -> StopCounts {
    registry
        .lock()
        .map(|bridges| bridges.stops())
        .unwrap_or_default()
}

fn wanted_bridges_of_project(project: &str) -> Vec<WantedBridge> {
    let plugins = speedwave_runtime::api::plugin::list_verified_plugins();
    let integrations = speedwave_runtime::api::config::resolve_project_config(project);
    match (plugins, integrations) {
        (Ok(plugins), Ok((_, integrations))) => wanted_bridges(
            plugins.iter().map(|plugin| plugin.manifest()),
            &integrations,
        ),
        (Err(_), _) => {
            log::warn!(
                "plugin bridges of project '{project}': the installed plugins are unreadable"
            );
            Vec::new()
        }
        (_, Err(_)) => {
            log::warn!("plugin bridges of project '{project}': the settings are unreadable");
            Vec::new()
        }
    }
}

fn wanted_bridges<'a>(
    manifests: impl IntoIterator<Item = &'a PluginManifest>,
    integrations: &ResolvedIntegrationsConfig,
) -> Vec<WantedBridge> {
    manifests
        .into_iter()
        .filter(|manifest| integrations.is_plugin_enabled(manifest.config_key()))
        .filter_map(|manifest| {
            manifest.host_bridge.as_ref().map(|bridge| WantedBridge {
                slug: manifest.slug.clone(),
                manifest: bridge.clone(),
            })
        })
        .collect()
}

fn ensure_pairs(
    project: &str,
    wanted: &[WantedBridge],
    registry: &SharedPluginBridges,
    seen: &StopCounts,
    sink: &EventSink,
) {
    for pair in wanted {
        let key = PluginBridgeKey::new(project, &pair.slug);
        if may_start(registry, &key, seen) {
            match spawn_one(&key, pair.manifest.clone(), sink) {
                Ok(bridge) => register_running(registry, key, bridge, seen),
                Err(error) => register_failure(registry, key, error, seen),
            }
        }
    }
}

fn may_start(registry: &SharedPluginBridges, key: &PluginBridgeKey, seen: &StopCounts) -> bool {
    registry
        .lock()
        .map(|bridges| bridges.may_start(key, seen))
        .unwrap_or(false)
}

fn spawn_one(
    key: &PluginBridgeKey,
    manifest: HostBridgeManifest,
    sink: &EventSink,
) -> Result<PluginHostBridge, String> {
    let started = PluginHostBridge::new(&key.project, &key.slug, manifest)
        .and_then(|bridge| start_with_events(bridge, key, sink));
    if let Ok(bridge) = &started {
        log::info!(
            "plugin bridge '{}' of project '{}' started on port {}",
            key.slug,
            key.project,
            bridge.port()
        );
    }
    started.map_err(|e| e.to_string())
}

fn start_with_events(
    mut bridge: PluginHostBridge,
    key: &PluginBridgeKey,
    sink: &EventSink,
) -> anyhow::Result<PluginHostBridge> {
    let sink = sink.clone();
    let event_key = key.clone();
    bridge.set_event_callback(Arc::new(move |evt| {
        log_and_emit_event(&sink, &event_key, evt)
    }));
    bridge.start().map(|()| bridge)
}

fn register_running(
    registry: &SharedPluginBridges,
    key: PluginBridgeKey,
    bridge: PluginHostBridge,
    seen: &StopCounts,
) {
    let rejected = match registry.lock() {
        Ok(mut bridges) => bridges.register_running(key.clone(), bridge, seen),
        Err(_) => {
            log::error!("plugin bridge not registered, registry mutex poisoned; dropping bridge");
            None
        }
    };
    if let Some(bridge) = rejected {
        drop(bridge);
        discard_state_of_removed_pair(&key);
    }
}

fn discard_state_of_removed_pair(key: &PluginBridgeKey) {
    let plugin_installed = plugin::slug_for_key(&key.slug).is_some();
    let project_registered = project::registered_project_names()
        .map_or(true, |names| names.iter().any(|name| name == &key.project));
    discard_state_if_gone(key, plugin_installed, project_registered);
}

fn discard_state_if_gone(key: &PluginBridgeKey, plugin_installed: bool, project_registered: bool) {
    if (!plugin_installed || !project_registered)
        && plugin::remove_bridge_state(&key.project, &key.slug).is_err()
    {
        log::warn!("the state of a stopped plugin bridge was not removed completely");
    }
}

fn register_failure(
    registry: &SharedPluginBridges,
    key: PluginBridgeKey,
    error: String,
    seen: &StopCounts,
) {
    log::error!(
        "plugin bridge '{}' of project '{}' did not start",
        key.slug,
        key.project
    );
    let accepted = match registry.lock() {
        Ok(mut bridges) => bridges.record_failure(key.clone(), error, seen),
        Err(_) => {
            log::error!("plugin bridge failure not recorded, registry mutex poisoned");
            true
        }
    };
    if !accepted {
        discard_state_of_removed_pair(&key);
    }
}

fn stop_taken(take: impl FnOnce(&mut PluginBridges) -> Vec<TakenBridge>) {
    match global_plugin_bridges() {
        Some(registry) => stop_in(registry, take),
        None => log::warn!("plugin bridge stop skipped: no registry"),
    }
}

fn stop_in(
    registry: &SharedPluginBridges,
    take: impl FnOnce(&mut PluginBridges) -> Vec<TakenBridge>,
) {
    match registry.lock().map(|mut bridges| take(&mut bridges)) {
        Ok(taken) => taken
            .into_iter()
            .for_each(|(key, bridge)| stop_logged(&key, bridge)),
        Err(_) => log::warn!("plugin bridge stop skipped, registry mutex poisoned"),
    }
}

fn stop_logged(key: &PluginBridgeKey, mut bridge: PluginHostBridge) {
    if bridge.stop().is_err() {
        log::warn!("plugin bridge stop failed");
    }
    discard_state_of_removed_pair(key);
}

fn log_and_emit_event(sink: &EventSink, key: &PluginBridgeKey, evt: PluginBridgeEvent) {
    let slug = &key.slug;
    let project = &key.project;
    match &evt {
        PluginBridgeEvent::SlotOccupied { role } => {
            log::info!("plugin bridge[{project}/{slug}] slot occupied by role '{role}'")
        }
        PluginBridgeEvent::Paired { roles } => log::info!(
            "plugin bridge[{project}/{slug}] paired: {} role(s) connected ({roles:?})",
            roles.len()
        ),
        PluginBridgeEvent::Disconnected { reason } => {
            log::warn!("plugin bridge[{project}/{slug}] disconnected: {reason}")
        }
        PluginBridgeEvent::PairBusy => log::warn!(
            "plugin bridge[{project}/{slug}] pair busy: new connection rejected (existing pair active)"
        ),
        PluginBridgeEvent::EvictedOlder { role } => {
            log::warn!("plugin bridge[{project}/{slug}] evicted older connection for role '{role}'")
        }
        PluginBridgeEvent::PendingTimeout { role } => {
            log::warn!("plugin bridge[{project}/{slug}] pending slot timeout for role '{role}'")
        }
    }
    match serde_json::to_value(&evt) {
        Ok(serde_json::Value::Object(mut map)) => {
            map.insert("project".into(), serde_json::Value::String(project.clone()));
            map.insert("slug".into(), serde_json::Value::String(slug.clone()));
            sink(serde_json::Value::Object(map));
        }
        Ok(_) => log::error!("plugin bridge[{project}/{slug}] event is not an object"),
        Err(_) => log::error!("plugin bridge[{project}/{slug}] event could not be serialized"),
    }
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "test module")]
mod tests {
    use super::*;
    use crate::bridges::plugin_bridge_registry::PluginBridgeLookup;
    use std::sync::Mutex;

    fn manifest(slug: &str, bridge: bool) -> PluginManifest {
        let host_bridge = r#","host_bridge":{"url_env":"X_URL","token_env":"X_TOKEN","display_name":"X","roles":{"worker":{"scheme":"header","name":"x-auth"}}}"#;
        serde_json::from_str(&format!(
            r#"{{"name":"{slug}","slug":"{slug}","version":"1.0.0","description":"x"{}}}"#,
            if bridge { host_bridge } else { "" }
        ))
        .unwrap()
    }

    fn wanted_of(slug: &str, manifest: &PluginManifest) -> WantedBridge {
        WantedBridge {
            slug: slug.to_string(),
            manifest: manifest.host_bridge.clone().unwrap(),
        }
    }

    fn registry() -> SharedPluginBridges {
        SharedPluginBridges::default()
    }

    fn ensure(project: &str, wanted: &[WantedBridge], registry: &SharedPluginBridges) {
        let (sink, _) = sink();
        let seen = stops_of(registry);
        ensure_pairs(project, wanted, registry, &seen, &sink);
    }

    fn sink() -> (EventSink, Arc<Mutex<Vec<serde_json::Value>>>) {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let seen_in_sink = seen.clone();
        let sink: EventSink = Arc::new(move |payload| seen_in_sink.lock().unwrap().push(payload));
        (sink, seen)
    }

    fn port_of(registry: &SharedPluginBridges, project: &str, slug: &str) -> Option<u16> {
        match registry
            .lock()
            .unwrap()
            .lookup(&PluginBridgeKey::new(project, slug))
        {
            PluginBridgeLookup::Running(bridge) => Some(bridge.port()),
            _ => None,
        }
    }

    #[test]
    fn only_enabled_plugins_with_a_bridge_are_wanted() {
        let figma = manifest("figma", true);
        let disabled = manifest("disabled", true);
        let plain = manifest("plain", false);
        let mut integrations = ResolvedIntegrationsConfig::default();
        integrations.plugins.insert("figma".into(), true);
        integrations.plugins.insert("disabled".into(), false);
        integrations.plugins.insert("plain".into(), true);

        let wanted = wanted_bridges([&figma, &disabled, &plain], &integrations);

        let slugs: Vec<&str> = wanted.iter().map(|w| w.slug.as_str()).collect();
        assert_eq!(slugs, ["figma"]);
    }

    #[test]
    #[serial_test::parallel(host_addressing)]
    fn a_running_bridge_keeps_its_port_when_the_stack_starts_again() {
        let figma = manifest("figma", true);
        let wanted = [wanted_of("figma", &figma)];
        let registry = registry();

        ensure("mgr-restart", &wanted, &registry);
        let first = port_of(&registry, "mgr-restart", "figma").unwrap();
        ensure("mgr-restart", &wanted, &registry);

        assert_eq!(port_of(&registry, "mgr-restart", "figma"), Some(first));
    }

    #[test]
    #[serial_test::parallel(host_addressing)]
    fn a_pair_that_cannot_open_a_port_is_recorded_with_its_error_and_the_others_start() {
        let figma = manifest("figma", true);
        let mut broken = manifest("broken", true);
        broken.host_bridge.as_mut().unwrap().roles.clear();
        let wanted = [wanted_of("broken", &broken), wanted_of("figma", &figma)];
        let registry = registry();

        ensure("mgr-presale", &wanted, &registry);

        assert!(matches!(
            registry
                .lock()
                .unwrap()
                .lookup(&PluginBridgeKey::new("mgr-presale", "broken")),
            PluginBridgeLookup::Failed(error) if error.contains("roles must not be empty")
        ));
        assert!(port_of(&registry, "mgr-presale", "figma").is_some());
    }

    #[test]
    #[serial_test::parallel(host_addressing)]
    fn a_pair_disabled_while_an_apply_was_reading_the_settings_is_not_started() {
        let figma = manifest("figma", true);
        let wanted = [wanted_of("figma", &figma)];
        let registry = registry();
        let (sink, _) = sink();
        let seen = stops_of(&registry);

        stop_in(&registry, |bridges| {
            bridges
                .take_pair(&PluginBridgeKey::new("mgr-disabled", "figma"))
                .into_iter()
                .collect()
        });
        ensure_pairs("mgr-disabled", &wanted, &registry, &seen, &sink);

        assert_eq!(port_of(&registry, "mgr-disabled", "figma"), None);
    }

    #[test]
    #[serial_test::parallel(host_addressing)]
    fn a_plugin_removed_while_an_apply_was_reading_the_settings_is_not_started() {
        let figma = manifest("figma", true);
        let wanted = [wanted_of("figma", &figma)];
        let registry = registry();
        let (sink, _) = sink();
        let seen = stops_of(&registry);

        stop_in(&registry, |bridges| bridges.take_plugin("figma"));
        ensure_pairs("mgr-removed", &wanted, &registry, &seen, &sink);

        assert_eq!(port_of(&registry, "mgr-removed", "figma"), None);
    }

    #[test]
    #[serial_test::parallel(host_addressing)]
    fn a_pair_stopped_after_its_start_read_the_plugins_leaves_no_bridge_and_no_state() {
        let figma = manifest("figma", true);
        let key = PluginBridgeKey::new("mgr-removal", "figma");
        let registry = registry();
        let (sink, _) = sink();
        let seen = stops_of(&registry);
        let bridge = spawn_one(&key, figma.host_bridge.clone().unwrap(), &sink).unwrap();

        stop_in(&registry, |bridges| bridges.take_plugin("figma"));
        register_running(&registry, key.clone(), bridge, &seen);

        assert_eq!(port_of(&registry, "mgr-removal", "figma"), None);
        let storage = plugin::bridge_storage("mgr-removal", "figma").unwrap();
        assert!(!storage.token_path().exists());
    }

    #[test]
    #[serial_test::parallel(host_addressing)]
    fn a_bridge_stopped_for_a_removed_plugin_leaves_no_token() {
        let figma = manifest("figma", true);
        let key = PluginBridgeKey::new("mgr-gone-plugin", "figma");
        let registry = registry();
        let (sink, _) = sink();
        let seen = stops_of(&registry);
        let bridge = spawn_one(&key, figma.host_bridge.clone().unwrap(), &sink).unwrap();
        register_running(&registry, key.clone(), bridge, &seen);
        let storage = plugin::bridge_storage("mgr-gone-plugin", "figma").unwrap();
        assert!(storage.token_path().exists());

        stop_in(&registry, |bridges| bridges.take_plugin("figma"));

        assert_eq!(port_of(&registry, "mgr-gone-plugin", "figma"), None);
        assert!(!storage.token_path().exists());
    }

    #[test]
    #[serial_test::parallel(host_addressing)]
    fn the_state_of_a_pair_stays_while_its_plugin_and_project_exist() {
        let figma = manifest("figma", true);
        let key = PluginBridgeKey::new("mgr-kept", "figma");
        let (sink, _) = sink();
        let mut bridge = spawn_one(&key, figma.host_bridge.clone().unwrap(), &sink).unwrap();
        bridge.stop().unwrap();
        let storage = plugin::bridge_storage("mgr-kept", "figma").unwrap();

        discard_state_if_gone(&key, true, true);
        let kept = storage.token_path().exists();
        discard_state_if_gone(&key, false, true);

        assert!(kept);
        assert!(!storage.token_path().exists());
    }

    #[test]
    #[serial_test::parallel(host_addressing)]
    fn a_pair_whose_start_fails_keeps_its_previously_saved_token() {
        let figma = manifest("figma", true);
        let wanted = [wanted_of("figma", &figma)];
        let key = PluginBridgeKey::new("mgr-start-fails", "figma");
        let registry = registry();
        let (sink, _) = sink();
        let mut saved = spawn_one(&key, figma.host_bridge.clone().unwrap(), &sink).unwrap();
        saved.stop().unwrap();
        let storage = plugin::bridge_storage("mgr-start-fails", "figma").unwrap();
        let token = std::fs::read(storage.token_path()).unwrap();
        let blocker = storage.lock_dir().parent().unwrap().to_path_buf();
        let _ = std::fs::remove_dir_all(&blocker);
        std::fs::write(&blocker, b"not a directory").unwrap();

        ensure("mgr-start-fails", &wanted, &registry);

        std::fs::remove_file(&blocker).unwrap();
        assert!(matches!(
            registry.lock().unwrap().lookup(&key),
            PluginBridgeLookup::Failed(_)
        ));
        assert_eq!(std::fs::read(storage.token_path()).unwrap(), token);
    }

    #[test]
    #[serial_test::parallel(host_addressing)]
    fn a_failure_recorded_for_a_pair_removed_after_the_snapshot_leaves_no_state() {
        let figma = manifest("figma", true);
        let key = PluginBridgeKey::new("mgr-failed-removed", "figma");
        let registry = registry();
        let (sink, _) = sink();
        let seen = stops_of(&registry);
        let mut saved = spawn_one(&key, figma.host_bridge.clone().unwrap(), &sink).unwrap();
        saved.stop().unwrap();
        let storage = plugin::bridge_storage("mgr-failed-removed", "figma").unwrap();
        assert!(storage.token_path().exists());

        stop_in(&registry, |bridges| bridges.take_plugin("figma"));
        register_failure(&registry, key.clone(), "bind failed".to_string(), &seen);

        assert!(matches!(
            registry.lock().unwrap().lookup(&key),
            PluginBridgeLookup::Absent
        ));
        assert!(!storage.token_path().exists());
    }

    #[test]
    fn an_event_carries_the_project_and_the_plugin() {
        let (sink, seen) = sink();

        log_and_emit_event(
            &sink,
            &PluginBridgeKey::new("resql", "figma"),
            PluginBridgeEvent::Paired {
                roles: vec!["worker".into()],
            },
        );

        let events = seen.lock().unwrap();
        assert_eq!(events[0]["project"], "resql");
        assert_eq!(events[0]["slug"], "figma");
        assert_eq!(events[0]["kind"], "paired");
    }
}

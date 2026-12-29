use std::sync::{Arc, OnceLock};

use speedwave_runtime::api::config::ResolvedIntegrationsConfig;
use speedwave_runtime::api::plugin::{HostBridgeManifest, PluginManifest};
use tauri::{AppHandle, Emitter};

use crate::bridges::plugin_bridge_registry::{PluginBridgeKey, PluginBridges};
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

pub(crate) fn ensure_for_project(project: &str, app_handle: &AppHandle) {
    let handle = app_handle.clone();
    let sink: EventSink = Arc::new(move |payload| {
        let _ = handle.emit("plugin_bridge_event", payload);
    });
    match global_plugin_bridges() {
        Some(registry) => {
            let wanted = wanted_bridges_of_project(project);
            ensure_pairs(project, &wanted, registry, &sink);
        }
        None => log::warn!("plugin bridges of project '{project}' not started: no registry"),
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

fn stop_taken(take: impl FnOnce(&mut PluginBridges) -> Vec<PluginHostBridge>) {
    let Some(registry) = global_plugin_bridges() else {
        log::warn!("plugin bridge stop skipped: no registry");
        return;
    };
    let taken = match registry.lock() {
        Ok(mut bridges) => take(&mut bridges),
        Err(e) => {
            log::warn!("plugin bridge stop skipped, mutex poisoned: {e}");
            return;
        }
    };
    for mut bridge in taken {
        if let Err(e) = bridge.stop() {
            log::warn!("plugin bridge stop error: {e}");
        }
    }
}

fn wanted_bridges_of_project(project: &str) -> Vec<WantedBridge> {
    let plugins = match speedwave_runtime::api::plugin::list_verified_plugins() {
        Ok(plugins) => plugins,
        Err(e) => {
            log::warn!("plugin bridges of project '{project}': list_verified_plugins failed: {e}");
            return Vec::new();
        }
    };
    let integrations = match speedwave_runtime::api::config::resolve_project_config(project) {
        Ok((_, integrations)) => integrations,
        Err(e) => {
            log::warn!("plugin bridges of project '{project}': settings unreadable: {e:#}");
            return Vec::new();
        }
    };
    wanted_bridges(
        plugins.iter().map(|plugin| plugin.manifest()),
        &integrations,
    )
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
    sink: &EventSink,
) {
    for pair in wanted {
        let key = PluginBridgeKey::new(project, &pair.slug);
        if is_running(registry, &key) {
            continue;
        }
        match spawn_one(&key, pair.manifest.clone(), sink) {
            Ok(bridge) => register_running(registry, key, bridge),
            Err(error) => register_failure(registry, key, error),
        }
    }
}

fn is_running(registry: &SharedPluginBridges, key: &PluginBridgeKey) -> bool {
    registry
        .lock()
        .map(|bridges| bridges.is_running(key))
        .unwrap_or(false)
}

fn spawn_one(
    key: &PluginBridgeKey,
    manifest: HostBridgeManifest,
    sink: &EventSink,
) -> Result<PluginHostBridge, String> {
    let mut bridge =
        PluginHostBridge::new(&key.project, &key.slug, manifest).map_err(|e| e.to_string())?;
    let sink = sink.clone();
    let event_key = key.clone();
    bridge.set_event_callback(Arc::new(move |evt| {
        log_and_emit_event(&sink, &event_key, evt)
    }));
    bridge.start().map_err(|e| e.to_string())?;
    log::info!(
        "plugin bridge '{}' of project '{}' started on port {}",
        key.slug,
        key.project,
        bridge.port()
    );
    Ok(bridge)
}

fn register_running(
    registry: &SharedPluginBridges,
    key: PluginBridgeKey,
    bridge: PluginHostBridge,
) {
    let replaced = match registry.lock() {
        Ok(mut bridges) => bridges.insert_running(key, bridge),
        Err(e) => {
            log::error!("plugin bridge not registered, mutex poisoned: {e}; dropping bridge");
            None
        }
    };
    drop(replaced);
}

fn register_failure(registry: &SharedPluginBridges, key: PluginBridgeKey, error: String) {
    log::error!(
        "plugin bridge '{}' of project '{}' did not start: {error}",
        key.slug,
        key.project
    );
    match registry.lock() {
        Ok(mut bridges) => bridges.record_failure(key, error),
        Err(e) => log::error!("plugin bridge failure not recorded, mutex poisoned: {e}"),
    }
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
        Err(e) => log::error!("plugin bridge[{project}/{slug}] serialize event: {e}"),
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
        let (sink, _) = sink();

        ensure_pairs("mgr-restart", &wanted, &registry, &sink);
        let first = port_of(&registry, "mgr-restart", "figma").unwrap();
        ensure_pairs("mgr-restart", &wanted, &registry, &sink);

        assert_eq!(port_of(&registry, "mgr-restart", "figma"), Some(first));
    }

    #[test]
    #[serial_test::parallel(host_addressing)]
    fn two_projects_get_two_bridges_on_different_ports() {
        let figma = manifest("figma", true);
        let wanted = [wanted_of("figma", &figma)];
        let registry = registry();
        let (sink, _) = sink();

        ensure_pairs("mgr-resql", &wanted, &registry, &sink);
        ensure_pairs("mgr-speedwave", &wanted, &registry, &sink);

        let resql = port_of(&registry, "mgr-resql", "figma").unwrap();
        let speedwave = port_of(&registry, "mgr-speedwave", "figma").unwrap();
        assert_ne!(resql, speedwave);
    }

    #[test]
    #[serial_test::parallel(host_addressing)]
    fn a_pair_that_cannot_open_a_port_is_recorded_with_its_error_and_the_others_start() {
        let figma = manifest("figma", true);
        let mut broken = manifest("broken", true);
        broken.host_bridge.as_mut().unwrap().roles.clear();
        let wanted = [wanted_of("broken", &broken), wanted_of("figma", &figma)];
        let registry = registry();
        let (sink, _) = sink();

        ensure_pairs("mgr-presale", &wanted, &registry, &sink);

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

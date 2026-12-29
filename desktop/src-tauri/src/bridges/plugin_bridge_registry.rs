use std::collections::HashMap;

use speedwave_runtime::api::compose::HostBridgeRegistration;

use crate::bridges::plugin_host_bridge::PluginHostBridge;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct PluginBridgeKey {
    pub(crate) project: String,
    pub(crate) slug: String,
}

impl PluginBridgeKey {
    pub(crate) fn new(project: &str, slug: &str) -> Self {
        Self {
            project: project.to_string(),
            slug: slug.to_string(),
        }
    }
}

pub(crate) enum PluginBridgeLookup<'a> {
    Running(&'a PluginHostBridge),
    Failed(&'a str),
    Absent,
}

pub(crate) struct PluginBridgeSnapshot {
    pub(crate) key: PluginBridgeKey,
    pub(crate) port: Option<u16>,
    pub(crate) paired: bool,
    pub(crate) error: Option<String>,
}

#[derive(Default)]
pub(crate) struct PluginBridges {
    running: HashMap<PluginBridgeKey, PluginHostBridge>,
    failed: HashMap<PluginBridgeKey, String>,
}

impl PluginBridges {
    pub(crate) fn lookup(&self, key: &PluginBridgeKey) -> PluginBridgeLookup<'_> {
        match (self.running.get(key), self.failed.get(key)) {
            (Some(bridge), _) => PluginBridgeLookup::Running(bridge),
            (None, Some(error)) => PluginBridgeLookup::Failed(error),
            (None, None) => PluginBridgeLookup::Absent,
        }
    }

    pub(crate) fn is_running(&self, key: &PluginBridgeKey) -> bool {
        self.running.contains_key(key)
    }

    pub(crate) fn insert_running(
        &mut self,
        key: PluginBridgeKey,
        bridge: PluginHostBridge,
    ) -> Option<PluginHostBridge> {
        self.failed.remove(&key);
        self.running.insert(key, bridge)
    }

    pub(crate) fn record_failure(&mut self, key: PluginBridgeKey, error: String) {
        self.failed.insert(key, error);
    }

    pub(crate) fn take_pair(&mut self, key: &PluginBridgeKey) -> Option<PluginHostBridge> {
        self.failed.remove(key);
        self.running.remove(key)
    }

    pub(crate) fn take_project(&mut self, project: &str) -> Vec<PluginHostBridge> {
        self.take_where(|key| key.project == project)
    }

    pub(crate) fn take_plugin(&mut self, slug: &str) -> Vec<PluginHostBridge> {
        self.take_where(|key| key.slug == slug)
    }

    pub(crate) fn take_all(&mut self) -> Vec<PluginHostBridge> {
        self.take_where(|_| true)
    }

    pub(crate) fn registrations(&self, project: &str) -> Vec<HostBridgeRegistration> {
        let mut registrations: Vec<HostBridgeRegistration> = self
            .running
            .iter()
            .filter(|(key, _)| key.project == project)
            .map(|(key, bridge)| {
                let info = bridge.compose_info();
                HostBridgeRegistration {
                    plugin_slug: key.slug.clone(),
                    port: info.port,
                    auth_token: info.auth_token,
                    url_env: bridge.manifest().url_env.clone(),
                    token_env: bridge.manifest().token_env.clone(),
                }
            })
            .collect();
        registrations.sort_by(|a, b| a.plugin_slug.cmp(&b.plugin_slug));
        registrations
    }

    pub(crate) fn snapshots(&self) -> Vec<PluginBridgeSnapshot> {
        let running = self
            .running
            .iter()
            .map(|(key, bridge)| PluginBridgeSnapshot {
                key: key.clone(),
                port: Some(bridge.port()),
                paired: bridge.is_paired(),
                error: None,
            });
        let failed = self.failed.iter().map(|(key, error)| PluginBridgeSnapshot {
            key: key.clone(),
            port: None,
            paired: false,
            error: Some(error.clone()),
        });
        running.chain(failed).collect()
    }

    fn take_where(&mut self, matches: impl Fn(&PluginBridgeKey) -> bool) -> Vec<PluginHostBridge> {
        self.failed.retain(|key, _| !matches(key));
        let keys: Vec<PluginBridgeKey> = self
            .running
            .keys()
            .filter(|key| matches(key))
            .cloned()
            .collect();
        keys.iter()
            .filter_map(|key| self.running.remove(key))
            .collect()
    }
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "test module")]
mod tests {
    use super::*;
    use speedwave_runtime::api::plugin::{
        HostBridgeCollisionPolicy, HostBridgeManifest, HostBridgeOriginPolicy, HostBridgeRoleAuth,
    };

    fn bridge(project: &str, slug: &str) -> PluginHostBridge {
        let roles = HashMap::from([(
            "worker".to_string(),
            HostBridgeRoleAuth::Header {
                name: "x-test-worker-auth".to_string(),
            },
        )]);
        let manifest = HostBridgeManifest {
            url_env: "TEST_BRIDGE_URL".into(),
            token_env: "TEST_BRIDGE_TOKEN".into(),
            roles,
            origin_policy: HostBridgeOriginPolicy::RejectIfPresent,
            max_frame_bytes: None,
            collision_policy: HostBridgeCollisionPolicy::EvictOlder,
            pending_slot_timeout_secs: None,
            display_name: "Test Bridge".into(),
            preferred_port: None,
            persistent_token: false,
        };
        let mut bridge = PluginHostBridge::new(project, slug, manifest).unwrap();
        bridge.start().unwrap();
        bridge
    }

    fn key(project: &str, slug: &str) -> PluginBridgeKey {
        PluginBridgeKey::new(project, slug)
    }

    fn registry() -> PluginBridges {
        let mut bridges = PluginBridges::default();
        for (project, slug) in [
            ("reg-resql", "figma"),
            ("reg-resql", "other"),
            ("reg-speedwave", "figma"),
        ] {
            bridges.insert_running(key(project, slug), bridge(project, slug));
        }
        bridges
    }

    #[test]
    #[serial_test::parallel(host_addressing)]
    fn registrations_hold_only_the_bridges_of_the_project_sorted_by_plugin() {
        let bridges = registry();

        let resql = bridges.registrations("reg-resql");
        let speedwave = bridges.registrations("reg-speedwave");

        let slugs: Vec<&str> = resql.iter().map(|r| r.plugin_slug.as_str()).collect();
        assert_eq!(slugs, ["figma", "other"]);
        assert_eq!(speedwave.len(), 1);
        assert_ne!(resql[0].port, speedwave[0].port);
        assert_ne!(resql[0].auth_token, speedwave[0].auth_token);
        assert!(bridges.registrations("reg-presale").is_empty());
    }

    #[test]
    #[serial_test::parallel(host_addressing)]
    fn taking_one_pair_leaves_the_other_pairs_running() {
        let mut bridges = registry();

        let taken = bridges.take_pair(&key("reg-resql", "figma"));

        assert!(taken.is_some());
        assert!(!bridges.is_running(&key("reg-resql", "figma")));
        assert!(bridges.is_running(&key("reg-resql", "other")));
        assert!(bridges.is_running(&key("reg-speedwave", "figma")));
    }

    #[test]
    #[serial_test::parallel(host_addressing)]
    fn taking_a_project_or_a_plugin_takes_every_matching_pair() {
        let mut project = registry();
        let mut plugin = registry();

        let of_project = project.take_project("reg-resql");
        let of_plugin = plugin.take_plugin("figma");

        assert_eq!(of_project.len(), 2);
        assert!(project.is_running(&key("reg-speedwave", "figma")));
        assert_eq!(of_plugin.len(), 2);
        assert!(plugin.is_running(&key("reg-resql", "other")));
        assert_eq!(registry().take_all().len(), 3);
    }

    #[test]
    fn a_failure_is_kept_per_pair_and_cleared_by_a_start_or_a_take() {
        let mut bridges = PluginBridges::default();
        bridges.record_failure(key("reg-presale", "figma"), "bind failed".to_string());

        assert!(matches!(
            bridges.lookup(&key("reg-presale", "figma")),
            PluginBridgeLookup::Failed("bind failed")
        ));
        assert!(matches!(
            bridges.lookup(&key("reg-resql", "figma")),
            PluginBridgeLookup::Absent
        ));

        bridges.take_pair(&key("reg-presale", "figma"));

        assert!(matches!(
            bridges.lookup(&key("reg-presale", "figma")),
            PluginBridgeLookup::Absent
        ));
    }

    #[test]
    #[serial_test::parallel(host_addressing)]
    fn a_started_bridge_replaces_the_failure_of_its_pair() {
        let mut bridges = PluginBridges::default();
        bridges.record_failure(key("reg-retry", "figma"), "bind failed".to_string());

        bridges.insert_running(key("reg-retry", "figma"), bridge("reg-retry", "figma"));

        assert!(matches!(
            bridges.lookup(&key("reg-retry", "figma")),
            PluginBridgeLookup::Running(_)
        ));
        assert_eq!(bridges.snapshots().len(), 1);
    }

    #[test]
    #[serial_test::parallel(host_addressing)]
    fn snapshots_list_running_pairs_with_a_port_and_failed_pairs_with_an_error() {
        let mut bridges = PluginBridges::default();
        bridges.insert_running(key("reg-snap", "figma"), bridge("reg-snap", "figma"));
        bridges.record_failure(key("reg-snap-failed", "figma"), "bind failed".to_string());

        let mut snapshots = bridges.snapshots();
        snapshots.sort_by(|a, b| a.key.project.cmp(&b.key.project));

        assert!(snapshots[0].port.is_some() && snapshots[0].error.is_none());
        assert!(!snapshots[0].paired);
        assert!(snapshots[1].port.is_none());
        assert_eq!(snapshots[1].error.as_deref(), Some("bind failed"));
    }
}

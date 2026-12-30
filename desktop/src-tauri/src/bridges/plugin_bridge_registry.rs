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

pub(crate) type TakenBridge = (PluginBridgeKey, PluginHostBridge);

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

#[derive(Clone, Default)]
pub(crate) struct StopCounts {
    pairs: HashMap<PluginBridgeKey, u64>,
    projects: HashMap<String, u64>,
    plugins: HashMap<String, u64>,
    all: u64,
}

impl StopCounts {
    fn of(&self, key: &PluginBridgeKey) -> u64 {
        let count = |value: Option<&u64>| value.copied().unwrap_or(0);
        count(self.pairs.get(key))
            + count(self.projects.get(&key.project))
            + count(self.plugins.get(&key.slug))
            + self.all
    }
}

#[derive(Default)]
pub(crate) struct PluginBridges {
    running: HashMap<PluginBridgeKey, PluginHostBridge>,
    failed: HashMap<PluginBridgeKey, String>,
    stops: StopCounts,
}

impl PluginBridges {
    pub(crate) fn lookup(&self, key: &PluginBridgeKey) -> PluginBridgeLookup<'_> {
        match (self.running.get(key), self.failed.get(key)) {
            (Some(bridge), _) => PluginBridgeLookup::Running(bridge),
            (None, Some(error)) => PluginBridgeLookup::Failed(error),
            (None, None) => PluginBridgeLookup::Absent,
        }
    }

    pub(crate) fn stops(&self) -> StopCounts {
        self.stops.clone()
    }

    pub(crate) fn may_start(&self, key: &PluginBridgeKey, seen: &StopCounts) -> bool {
        !self.is_running(key) && self.stops.of(key) == seen.of(key)
    }

    fn is_running(&self, key: &PluginBridgeKey) -> bool {
        self.running.contains_key(key)
    }

    pub(crate) fn register_running(
        &mut self,
        key: PluginBridgeKey,
        bridge: PluginHostBridge,
        seen: &StopCounts,
    ) -> Option<PluginHostBridge> {
        if !self.may_start(&key, seen) {
            return Some(bridge);
        }
        self.failed.remove(&key);
        self.running.insert(key, bridge)
    }

    pub(crate) fn record_failure(
        &mut self,
        key: PluginBridgeKey,
        error: String,
        seen: &StopCounts,
    ) -> bool {
        let accepted = self.may_start(&key, seen);
        if accepted {
            self.failed.insert(key, error);
        }
        accepted
    }

    pub(crate) fn take_pair(&mut self, key: &PluginBridgeKey) -> Option<TakenBridge> {
        *self.stops.pairs.entry(key.clone()).or_insert(0) += 1;
        self.failed.remove(key);
        self.running.remove_entry(key)
    }

    pub(crate) fn take_project(&mut self, project: &str) -> Vec<TakenBridge> {
        *self.stops.projects.entry(project.to_string()).or_insert(0) += 1;
        self.take_where(|key| key.project == project)
    }

    pub(crate) fn take_plugin(&mut self, slug: &str) -> Vec<TakenBridge> {
        *self.stops.plugins.entry(slug.to_string()).or_insert(0) += 1;
        self.take_where(|key| key.slug == slug)
    }

    pub(crate) fn take_all(&mut self) -> Vec<TakenBridge> {
        self.stops.all += 1;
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

    fn take_where(&mut self, matches: impl Fn(&PluginBridgeKey) -> bool) -> Vec<TakenBridge> {
        self.failed.retain(|key, _| !matches(key));
        let keys: Vec<PluginBridgeKey> = self
            .running
            .keys()
            .filter(|key| matches(key))
            .cloned()
            .collect();
        keys.iter()
            .filter_map(|key| self.running.remove_entry(key))
            .collect()
    }
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "test module")]
mod tests {
    use super::*;
    use speedwave_runtime::api::plugin::{
        bridge_storage, HostBridgeCollisionPolicy, HostBridgeManifest, HostBridgeOriginPolicy,
        HostBridgeRoleAuth,
    };
    use std::path::Path;

    fn bridge(data_dir: &Path, project: &str, slug: &str) -> PluginHostBridge {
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
        let storage = bridge_storage(data_dir, project, slug).unwrap();
        let mut bridge = PluginHostBridge::new(slug, manifest, &storage).unwrap();
        bridge.start().unwrap();
        bridge
    }

    fn key(project: &str, slug: &str) -> PluginBridgeKey {
        PluginBridgeKey::new(project, slug)
    }

    fn add(bridges: &mut PluginBridges, data_dir: &Path, project: &str, slug: &str) {
        let seen = bridges.stops();
        let rejected =
            bridges.register_running(key(project, slug), bridge(data_dir, project, slug), &seen);
        assert!(rejected.is_none());
    }

    fn registry(data_dir: &Path) -> PluginBridges {
        let mut bridges = PluginBridges::default();
        for (project, slug) in [
            ("reg-resql", "figma"),
            ("reg-resql", "other"),
            ("reg-speedwave", "figma"),
        ] {
            add(&mut bridges, data_dir, project, slug);
        }
        bridges
    }

    #[test]
    #[serial_test::parallel(host_addressing)]
    fn registrations_hold_only_the_bridges_of_the_project_sorted_by_plugin() {
        let tmp = tempfile::tempdir().unwrap();
        let bridges = registry(tmp.path());

        let resql = bridges.registrations("reg-resql");
        let speedwave = bridges.registrations("reg-speedwave");

        let slugs: Vec<&str> = resql.iter().map(|r| r.plugin_slug.as_str()).collect();
        assert_eq!(slugs, ["figma", "other"]);
        assert_eq!(speedwave.len(), 1);
        assert!(bridges.registrations("reg-presale").is_empty());
    }

    #[test]
    #[serial_test::parallel(host_addressing)]
    fn taking_one_pair_leaves_the_other_pairs_running() {
        let tmp = tempfile::tempdir().unwrap();
        let mut bridges = registry(tmp.path());

        let taken = bridges.take_pair(&key("reg-resql", "figma"));

        assert!(taken.is_some());
        assert!(!bridges.is_running(&key("reg-resql", "figma")));
        assert!(bridges.is_running(&key("reg-resql", "other")));
        assert!(bridges.is_running(&key("reg-speedwave", "figma")));
    }

    #[test]
    #[serial_test::parallel(host_addressing)]
    fn taking_a_project_or_a_plugin_takes_every_matching_pair() {
        let tmp = tempfile::tempdir().unwrap();
        let mut project = registry(tmp.path());
        let mut plugin = registry(tmp.path());

        let of_project = project.take_project("reg-resql");
        let of_plugin = plugin.take_plugin("figma");

        assert_eq!(of_project.len(), 2);
        assert!(project.is_running(&key("reg-speedwave", "figma")));
        assert_eq!(of_plugin.len(), 2);
        assert!(plugin.is_running(&key("reg-resql", "other")));
        assert_eq!(registry(tmp.path()).take_all().len(), 3);
    }

    #[test]
    #[serial_test::parallel(host_addressing)]
    fn a_taken_bridge_comes_with_the_key_of_its_pair() {
        let tmp = tempfile::tempdir().unwrap();
        let mut bridges = registry(tmp.path());

        let (pair_key, _) = bridges.take_pair(&key("reg-resql", "other")).unwrap();
        let mut plugin_keys: Vec<PluginBridgeKey> = bridges
            .take_plugin("figma")
            .into_iter()
            .map(|(taken_key, _)| taken_key)
            .collect();
        plugin_keys.sort_by(|a, b| a.project.cmp(&b.project));

        assert_eq!(pair_key, key("reg-resql", "other"));
        assert_eq!(
            plugin_keys,
            [key("reg-resql", "figma"), key("reg-speedwave", "figma")]
        );
    }

    #[test]
    #[serial_test::parallel(host_addressing)]
    fn a_pair_is_accepted_again_with_a_snapshot_taken_after_its_stop() {
        let tmp = tempfile::tempdir().unwrap();
        let mut bridges = PluginBridges::default();
        let stale = bridges.stops();
        bridges.take_pair(&key("reg-again", "figma"));
        let fresh = bridges.stops();

        let rejected = bridges.register_running(
            key("reg-again", "figma"),
            bridge(tmp.path(), "reg-again", "figma"),
            &stale,
        );
        let accepted = bridges.register_running(
            key("reg-again", "figma"),
            bridge(tmp.path(), "reg-again", "figma"),
            &fresh,
        );

        assert!(rejected.is_some());
        assert!(accepted.is_none());
        assert!(bridges.is_running(&key("reg-again", "figma")));
    }

    #[test]
    fn a_failure_is_kept_per_pair_and_cleared_by_a_take() {
        let mut bridges = PluginBridges::default();
        let seen = bridges.stops();
        bridges.record_failure(
            key("reg-presale", "figma"),
            "bind failed".to_string(),
            &seen,
        );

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
        let tmp = tempfile::tempdir().unwrap();
        let mut bridges = PluginBridges::default();
        let seen = bridges.stops();
        bridges.record_failure(key("reg-retry", "figma"), "bind failed".to_string(), &seen);

        add(&mut bridges, tmp.path(), "reg-retry", "figma");

        assert!(matches!(
            bridges.lookup(&key("reg-retry", "figma")),
            PluginBridgeLookup::Running(_)
        ));
        assert_eq!(bridges.snapshots().len(), 1);
    }

    #[test]
    #[serial_test::parallel(host_addressing)]
    fn snapshots_list_running_pairs_with_a_port_and_failed_pairs_with_an_error() {
        let tmp = tempfile::tempdir().unwrap();
        let mut bridges = PluginBridges::default();
        add(&mut bridges, tmp.path(), "reg-snap", "figma");
        let seen = bridges.stops();
        bridges.record_failure(
            key("reg-snap-failed", "figma"),
            "bind failed".to_string(),
            &seen,
        );

        let mut snapshots = bridges.snapshots();
        snapshots.sort_by(|a, b| a.key.project.cmp(&b.key.project));

        assert!(snapshots[0].port.is_some() && snapshots[0].error.is_none());
        assert!(!snapshots[0].paired);
        assert!(snapshots[1].port.is_none());
        assert_eq!(snapshots[1].error.as_deref(), Some("bind failed"));
    }

    #[test]
    #[serial_test::parallel(host_addressing)]
    fn a_second_bridge_for_a_running_pair_is_rejected_and_the_first_keeps_its_port() {
        let tmp = tempfile::tempdir().unwrap();
        let mut bridges = PluginBridges::default();
        let seen = bridges.stops();
        let first = bridge(tmp.path(), "reg-twice", "figma");
        let first_port = first.port();
        bridges.register_running(key("reg-twice", "figma"), first, &seen);

        let rejected = bridges.register_running(
            key("reg-twice", "figma"),
            bridge(tmp.path(), "reg-twice", "figma"),
            &seen,
        );

        assert!(rejected.is_some());
        let registrations = bridges.registrations("reg-twice");
        assert_eq!(registrations.len(), 1);
        assert_eq!(registrations[0].port, first_port);
    }

    #[test]
    #[serial_test::parallel(host_addressing)]
    fn a_stop_after_the_snapshot_rejects_a_bridge_for_that_pair_project_or_plugin() {
        let tmp = tempfile::tempdir().unwrap();
        let mut bridges = PluginBridges::default();
        let seen = bridges.stops();

        bridges.take_pair(&key("reg-stop-pair", "figma"));
        bridges.take_project("reg-stop-project");
        bridges.take_plugin("gone");

        for (project, slug) in [
            ("reg-stop-pair", "figma"),
            ("reg-stop-project", "figma"),
            ("reg-stop-plugin", "gone"),
        ] {
            let rejected = bridges.register_running(
                key(project, slug),
                bridge(tmp.path(), project, slug),
                &seen,
            );
            assert!(rejected.is_some(), "{project}/{slug}");
            assert!(!bridges.is_running(&key(project, slug)));
        }
    }

    #[test]
    #[serial_test::parallel(host_addressing)]
    fn a_stop_of_everything_after_the_snapshot_rejects_every_bridge() {
        let tmp = tempfile::tempdir().unwrap();
        let mut bridges = PluginBridges::default();
        let seen = bridges.stops();

        bridges.take_all();

        let rejected = bridges.register_running(
            key("reg-all-stop", "figma"),
            bridge(tmp.path(), "reg-all-stop", "figma"),
            &seen,
        );
        assert!(rejected.is_some());
    }

    #[test]
    #[serial_test::parallel(host_addressing)]
    fn a_stop_of_another_pair_does_not_reject_a_bridge() {
        let tmp = tempfile::tempdir().unwrap();
        let mut bridges = PluginBridges::default();
        let seen = bridges.stops();

        bridges.take_pair(&key("reg-other-stop", "other"));
        bridges.take_project("reg-elsewhere");
        bridges.take_plugin("elsewhere");

        let rejected = bridges.register_running(
            key("reg-other-stop", "figma"),
            bridge(tmp.path(), "reg-other-stop", "figma"),
            &seen,
        );
        assert!(rejected.is_none());
    }

    #[test]
    fn a_stop_after_the_snapshot_drops_a_failure_report_for_that_pair() {
        let mut bridges = PluginBridges::default();
        let seen = bridges.stops();

        bridges.take_pair(&key("reg-fail-stop", "figma"));
        bridges.record_failure(
            key("reg-fail-stop", "figma"),
            "bind failed".to_string(),
            &seen,
        );

        assert!(matches!(
            bridges.lookup(&key("reg-fail-stop", "figma")),
            PluginBridgeLookup::Absent
        ));
    }

    #[test]
    fn a_failure_is_accepted_until_its_pair_project_or_plugin_is_stopped() {
        let mut bridges = PluginBridges::default();
        let seen = bridges.stops();

        let before = bridges.record_failure(key("reg-ack", "figma"), "e".to_string(), &seen);
        bridges.take_pair(&key("reg-ack-pair", "figma"));
        bridges.take_project("reg-ack-project");
        bridges.take_plugin("gone");
        let outcomes: Vec<bool> = [
            ("reg-ack-pair", "figma"),
            ("reg-ack-project", "figma"),
            ("reg-ack-plugin", "gone"),
        ]
        .iter()
        .map(|(project, slug)| bridges.record_failure(key(project, slug), "e".to_string(), &seen))
        .collect();

        assert!(before);
        assert_eq!(outcomes, [false, false, false]);
    }
}

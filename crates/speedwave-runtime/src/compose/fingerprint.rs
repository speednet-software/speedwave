use super::secret_slots::{CLAUDE_SERVICE, HUB_SERVICE, PROXY_SERVICE};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

pub(crate) type Fingerprints = BTreeMap<String, BTreeMap<String, String>>;

pub(super) const PII_POLICY: &str = "PII policy";
pub(super) const ACCESS_MODE: &str = "access mode";
pub(super) const PROXY_CONFIG: &str = "proxy configuration";
pub(super) const LLM_KEYS: &str = "LLM provider keys";
pub(super) const INTEGRATIONS: &str = "enabled integrations";
pub(super) const GIT_HOSTS: &str = "git hosts";
pub(super) const LLM_PROVIDER: &str = "LLM provider";
pub(super) const CLAUDE_ENV: &str = "claude environment variables";
pub(super) const TELEMETRY: &str = "telemetry policy";
pub(super) const ORGANIZATION_SETTINGS: &str = "Claude organization settings";
pub(super) const RESOURCES: &str = "resource limits";
pub(super) const MCP_OS: &str = "mcp-os process address";
pub(super) const BROWSER: &str = "browser process address";
pub(super) const IMAGE: &str = "image version";
pub(super) const CREDENTIALS: &str = "credentials";
pub(super) const PLUGIN_PREFIX: &str = "plugin";
pub(super) const BRIDGE_PREFIX: &str = "host bridge";

pub(crate) fn is_host_address_input(name: &str) -> bool {
    name == MCP_OS
        || name == BROWSER
        || name
            .strip_prefix(BRIDGE_PREFIX)
            .is_some_and(|rest| rest.starts_with(' '))
}

pub(crate) fn is_claude_provider_input(service: &str, name: &str) -> bool {
    service == CLAUDE_SERVICE && name == LLM_PROVIDER
}

pub(super) struct SharedInput {
    pub(super) name: &'static str,
    pub(super) services: &'static [&'static str],
}

pub(super) const SHARED_INPUTS: &[SharedInput] = &[
    SharedInput {
        name: PII_POLICY,
        services: &[HUB_SERVICE, PROXY_SERVICE],
    },
    SharedInput {
        name: ACCESS_MODE,
        services: &[HUB_SERVICE, PROXY_SERVICE],
    },
    SharedInput {
        name: PROXY_CONFIG,
        services: &[PROXY_SERVICE],
    },
    SharedInput {
        name: LLM_KEYS,
        services: &[PROXY_SERVICE],
    },
    SharedInput {
        name: INTEGRATIONS,
        services: &[CLAUDE_SERVICE, HUB_SERVICE],
    },
    SharedInput {
        name: GIT_HOSTS,
        services: &[CLAUDE_SERVICE, PROXY_SERVICE],
    },
    SharedInput {
        name: LLM_PROVIDER,
        services: &[CLAUDE_SERVICE],
    },
    SharedInput {
        name: CLAUDE_ENV,
        services: &[CLAUDE_SERVICE],
    },
    SharedInput {
        name: TELEMETRY,
        services: &[CLAUDE_SERVICE],
    },
    SharedInput {
        name: ORGANIZATION_SETTINGS,
        services: &[CLAUDE_SERVICE],
    },
    SharedInput {
        name: RESOURCES,
        services: &[CLAUDE_SERVICE],
    },
    SharedInput {
        name: MCP_OS,
        services: &[HUB_SERVICE],
    },
    SharedInput {
        name: BROWSER,
        services: &[CLAUDE_SERVICE, HUB_SERVICE],
    },
];

#[derive(Default)]
pub(super) struct InputValues {
    pub(super) shared: BTreeMap<&'static str, Vec<u8>>,
    pub(super) owned: BTreeMap<String, BTreeMap<String, Vec<u8>>>,
}

impl InputValues {
    pub(super) fn add_service(&mut self, service: &str) {
        self.owned.entry(service.to_string()).or_default();
    }

    pub(super) fn add_owned(&mut self, service: &str, name: &str, value: &[u8]) {
        self.owned
            .entry(service.to_string())
            .or_default()
            .insert(name.to_string(), value.to_vec());
    }
}

pub(super) fn fingerprints(values: &InputValues, salt: &str) -> Fingerprints {
    values
        .owned
        .iter()
        .map(|(service, owned)| {
            let mut inputs = BTreeMap::new();
            for shared in SHARED_INPUTS
                .iter()
                .filter(|input| input.services.contains(&service.as_str()))
            {
                let value = values
                    .shared
                    .get(shared.name)
                    .map_or(&[][..], Vec::as_slice);
                inputs.insert(shared.name.to_string(), hash(salt, shared.name, value));
            }
            for (name, value) in owned {
                inputs.insert(name.clone(), hash(salt, name, value));
            }
            (service.clone(), inputs)
        })
        .collect()
}

fn hash(salt: &str, name: &str, value: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(salt.as_bytes());
    hasher.update([0u8]);
    hasher.update(name.as_bytes());
    hasher.update([0u8]);
    hasher.update(value);
    let mut hex = speedwave_crypto::hex_encode(&hasher.finalize());
    hex.truncate(16);
    hex
}

#[cfg(test)]
#[expect(
    clippy::unwrap_used,
    reason = "test code: panics on setup failure are acceptable"
)]
mod tests {
    use super::*;

    const WORKER: &str = "mcp-slack";

    fn synthetic() -> InputValues {
        let mut values = InputValues::default();
        for input in SHARED_INPUTS {
            values.shared.insert(input.name, b"v1".to_vec());
        }
        for service in [CLAUDE_SERVICE, PROXY_SERVICE, HUB_SERVICE, WORKER] {
            values.add_service(service);
            values.add_owned(service, IMAGE, b"img-1");
        }
        values.add_owned(WORKER, CREDENTIALS, b"cred-1");
        values.add_owned(CLAUDE_SERVICE, "plugin acme", b"tree-1");
        values.add_owned(WORKER, "plugin acme", b"tree-1");
        values
    }

    fn changed_services(before: &Fingerprints, after: &Fingerprints) -> Vec<String> {
        before
            .iter()
            .filter(|(service, inputs)| after.get(*service) != Some(*inputs))
            .map(|(service, _)| service.clone())
            .collect()
    }

    fn changed_names(before: &Fingerprints, after: &Fingerprints, service: &str) -> Vec<String> {
        let (before, after) = (&before[service], &after[service]);
        before
            .iter()
            .filter(|(name, hash)| after.get(*name) != Some(*hash))
            .map(|(name, _)| name.clone())
            .collect()
    }

    #[test]
    fn a_shared_input_changes_exactly_the_services_the_table_names() {
        let expected: [(&str, &[&str]); 13] = [
            (PII_POLICY, &["mcp-hub", "proxy"]),
            (ACCESS_MODE, &["mcp-hub", "proxy"]),
            (PROXY_CONFIG, &["proxy"]),
            (LLM_KEYS, &["proxy"]),
            (INTEGRATIONS, &["claude", "mcp-hub"]),
            (GIT_HOSTS, &["claude", "proxy"]),
            (LLM_PROVIDER, &["claude"]),
            (CLAUDE_ENV, &["claude"]),
            (TELEMETRY, &["claude"]),
            (ORGANIZATION_SETTINGS, &["claude"]),
            (RESOURCES, &["claude"]),
            (MCP_OS, &["mcp-hub"]),
            (BROWSER, &["claude", "mcp-hub"]),
        ];
        assert_eq!(expected.len(), SHARED_INPUTS.len());
        let before = fingerprints(&synthetic(), "salt");

        for (name, services) in expected {
            let mut values = synthetic();
            values.shared.insert(
                SHARED_INPUTS.iter().find(|i| i.name == name).unwrap().name,
                b"v2".to_vec(),
            );
            let after = fingerprints(&values, "salt");

            let mut changed = changed_services(&before, &after);
            changed.sort();
            assert_eq!(changed, services, "input {name}");
            assert!(!changed.contains(&WORKER.to_string()), "input {name}");
            for service in services {
                assert_eq!(changed_names(&before, &after, service), [name]);
            }
        }
    }

    #[test]
    fn an_owned_input_changes_only_its_own_service() {
        let before = fingerprints(&synthetic(), "salt");

        for (service, name) in [
            (WORKER, IMAGE),
            (WORKER, CREDENTIALS),
            (CLAUDE_SERVICE, IMAGE),
            (PROXY_SERVICE, IMAGE),
            (HUB_SERVICE, IMAGE),
        ] {
            let mut values = synthetic();
            values.add_owned(service, name, b"changed");
            let after = fingerprints(&values, "salt");

            assert_eq!(changed_services(&before, &after), [service]);
            assert_eq!(changed_names(&before, &after, service), [name]);
        }
    }

    #[test]
    fn a_plugin_tree_change_reaches_claude_and_the_plugin_worker() {
        let before = fingerprints(&synthetic(), "salt");
        let mut values = synthetic();
        values.add_owned(CLAUDE_SERVICE, "plugin acme", b"tree-2");
        values.add_owned(WORKER, "plugin acme", b"tree-2");

        let after = fingerprints(&values, "salt");

        let mut changed = changed_services(&before, &after);
        changed.sort();
        assert_eq!(changed, [CLAUDE_SERVICE, WORKER]);
    }

    #[test]
    fn fingerprints_are_stable_short_hex_and_salted() {
        let first = fingerprints(&synthetic(), "salt-a");

        assert_eq!(first, fingerprints(&synthetic(), "salt-a"));
        assert_ne!(first, fingerprints(&synthetic(), "salt-b"));
        assert!(first
            .values()
            .flat_map(BTreeMap::values)
            .all(|hash| hash.len() == 16 && hash.chars().all(|c| c.is_ascii_hexdigit())));
    }

    #[test]
    fn a_service_lists_only_the_shared_inputs_that_name_it() {
        let prints = fingerprints(&synthetic(), "salt");

        let names: Vec<&str> = prints[WORKER].keys().map(String::as_str).collect();

        assert_eq!(names, [CREDENTIALS, IMAGE, "plugin acme"]);
    }
}

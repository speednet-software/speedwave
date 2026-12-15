use std::collections::HashSet;
use std::net::IpAddr;

const RESERVATION_ROOT: &str = "/var/lib/cni/networks";

const CONTAINER_ID_LEN: usize = 64;

const SHORT_ID_LEN: usize = 12;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Reservation {
    network: String,
    address: String,
    container_id: String,
    age_secs: u64,
}

pub(super) fn remove_dead_with(
    candidates: &[String],
    nerdctl: &dyn Fn(&[&str]) -> anyhow::Result<String>,
    root_sh: &dyn Fn(&str) -> anyhow::Result<String>,
) -> anyhow::Result<Vec<Reservation>> {
    remove_dead_in(RESERVATION_ROOT, candidates, nerdctl, root_sh)
}

pub(super) fn removal_warning(project: &str, removed: &[Reservation]) -> Option<String> {
    if removed.is_empty() {
        return None;
    }
    let details: Vec<String> = removed
        .iter()
        .map(|r| {
            format!(
                "network {} address {} container {} age {}",
                r.network,
                r.address,
                &r.container_id[..SHORT_ID_LEN],
                format_age(r.age_secs)
            )
        })
        .collect();
    Some(format!(
        "removed {} dead CNI IP reservation(s) of project {project} before starting containers: {}",
        removed.len(),
        details.join("; ")
    ))
}

fn remove_dead_in(
    root: &str,
    candidates: &[String],
    nerdctl: &dyn Fn(&[&str]) -> anyhow::Result<String>,
    root_sh: &dyn Fn(&str) -> anyhow::Result<String>,
) -> anyhow::Result<Vec<Reservation>> {
    let networks = reservation_networks(candidates, nerdctl)?;
    if networks.is_empty() {
        return Ok(Vec::new());
    }
    let listing = root_sh(&listing_command(root, &networks))?;
    let reservations = parse_listing(&listing, &networks);
    if reservations.is_empty() {
        return Ok(Vec::new());
    }
    let running = running_container_ids(&nerdctl(&["ps", "-q", "--no-trunc"])?);
    let dead = dead_reservations(reservations, &running);
    if dead.is_empty() {
        return Ok(Vec::new());
    }
    root_sh(&deletion_command(root, &dead))?;
    Ok(dead)
}

fn reservation_networks(
    candidates: &[String],
    nerdctl: &dyn Fn(&[&str]) -> anyhow::Result<String>,
) -> anyhow::Result<Vec<String>> {
    let mut networks: Vec<String> = Vec::new();
    for candidate in candidates {
        let Some(name) = super::networks::cni_network_name_with(candidate, nerdctl)? else {
            continue;
        };
        if is_safe_network_name(&name) && !networks.contains(&name) {
            networks.push(name);
        }
    }
    Ok(networks)
}

fn is_safe_network_name(name: &str) -> bool {
    name.chars()
        .next()
        .is_some_and(|c| c.is_ascii_alphanumeric())
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
}

fn listing_command(root: &str, networks: &[String]) -> String {
    let names: Vec<String> = networks.iter().map(|n| format!("'{n}'")).collect();
    let script = format!(
        "now=$(date +%s)\n\
         for net in {names}; do\n\
         dir='{root}'/$net\n\
         [ -d \"$dir\" ] || continue\n\
         for f in \"$dir\"/*; do\n\
         [ -f \"$f\" ] || continue\n\
         id=$(head -n 1 \"$f\" 2>/dev/null | tr -d '\\r')\n\
         m=$(stat -c %Y \"$f\" 2>/dev/null || stat -f %m \"$f\" 2>/dev/null || echo \"$now\")\n\
         printf '%s\\t%s\\t%s\\t%s\\n' \"$net\" \"${{f##*/}}\" \"$id\" \"$((now - m))\"\n\
         done\n\
         done\n\
         true\n",
        names = names.join(" ")
    );
    super::wrap_base64_sh(&script)
}

fn parse_listing(output: &str, networks: &[String]) -> Vec<Reservation> {
    output
        .lines()
        .filter_map(|line| parse_listing_line(line, networks))
        .collect()
}

fn parse_listing_line(line: &str, networks: &[String]) -> Option<Reservation> {
    let mut fields = line.splitn(4, '\t');
    let network = fields.next()?;
    let address = fields.next()?;
    let reservation_id = fields.next()?;
    let age = fields.next()?;
    if !networks.iter().any(|n| n == network) || address.parse::<IpAddr>().is_err() {
        return None;
    }
    Some(Reservation {
        network: network.to_string(),
        address: address.to_string(),
        container_id: bare_container_id(reservation_id)?,
        age_secs: age.trim().parse().unwrap_or(0),
    })
}

fn bare_container_id(reservation_id: &str) -> Option<String> {
    let id = reservation_id
        .strip_prefix(crate::consts::CONTAINERD_NAMESPACE)?
        .strip_prefix('-')?;
    (id.len() == CONTAINER_ID_LEN && id.chars().all(|c| c.is_ascii_hexdigit()))
        .then(|| id.to_ascii_lowercase())
}

fn running_container_ids(ps_output: &str) -> HashSet<String> {
    ps_output
        .lines()
        .map(|line| line.trim().to_ascii_lowercase())
        .filter(|id| !id.is_empty())
        .collect()
}

fn dead_reservations(
    reservations: Vec<Reservation>,
    running: &HashSet<String>,
) -> Vec<Reservation> {
    reservations
        .into_iter()
        .filter(|r| !running.contains(&r.container_id))
        .collect()
}

fn deletion_command(root: &str, dead: &[Reservation]) -> String {
    let mut script = String::from("set -e\n");
    for r in dead {
        script.push_str(&format!(
            "rm -f -- '{root}'/'{}'/'{}'\n",
            r.network, r.address
        ));
    }
    super::wrap_base64_sh(&script)
}

fn format_age(secs: u64) -> String {
    match secs {
        s if s >= 86_400 => format!("{}d", s / 86_400),
        s if s >= 3_600 => format!("{}h", s / 3_600),
        s if s >= 60 => format!("{}m", s / 60),
        s => format!("{s}s"),
    }
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "test code asserts via unwrap")]
mod tests {
    use super::*;

    const NETWORK: &str = "speedwave_acme_acme_network";
    const DEAD_ID: &str = "1111111111111111111111111111111111111111111111111111111111111111";
    const LIVE_ID: &str = "2222222222222222222222222222222222222222222222222222222222222222";

    fn cni_inspect(name: &str) -> String {
        format!(r#"[{{"CNI": {{"name": "{name}", "plugins": []}}}}]"#)
    }

    fn swept() -> Vec<String> {
        vec![NETWORK.to_string()]
    }

    #[test]
    fn the_network_name_comes_from_the_cni_config_not_the_candidate() {
        let candidates = vec!["compose_created_alias".to_string()];
        let names = reservation_networks(&candidates, &|_| Ok(cni_inspect(NETWORK))).unwrap();
        assert_eq!(names, vec![NETWORK.to_string()]);
    }

    #[test]
    fn a_network_name_that_is_not_a_plain_token_is_not_used() {
        let candidates = vec!["a".to_string(), "b".to_string(), "c".to_string()];
        let names = ["../etc", "x'; reboot; '", "net_ok"];
        let calls = std::cell::Cell::new(0);
        let resolved = reservation_networks(&candidates, &|_| {
            let name = names[calls.get()];
            calls.set(calls.get() + 1);
            Ok(cni_inspect(name))
        })
        .unwrap();
        assert_eq!(resolved, vec!["net_ok".to_string()]);
    }

    #[test]
    fn listing_lines_with_a_non_address_name_or_an_unreadable_id_are_dropped() {
        let output = format!(
            "{n}\t10.4.1.2\tdefault-{DEAD_ID}\t90\n\
             {n}\tlock\t\t5\n\
             {n}\tlast_reserved_ip.0\tdefault-{DEAD_ID}\t5\n\
             {n}\t10.4.1.3\tdefault-abc\t5\n\
             {n}\t10.4.1.4\t{DEAD_ID}\t5\n\
             {n}\t10.4.1.5\tother-{DEAD_ID}\t5\n\
             {n}\tfd00::2\tdefault-{LIVE_ID}\t100000\n",
            n = NETWORK
        );
        let parsed = parse_listing(&output, &swept());
        let addresses: Vec<&str> = parsed.iter().map(|r| r.address.as_str()).collect();
        assert_eq!(addresses, vec!["10.4.1.2", "fd00::2"]);
        assert_eq!(parsed[0].age_secs, 90);
        assert_eq!(parsed[0].container_id, DEAD_ID);
    }

    #[test]
    fn a_listing_line_naming_a_network_that_was_not_listed_is_dropped() {
        let output = format!(
            "x'; touch /tmp/pwned; '\t10.4.1.2\tdefault-{DEAD_ID}\t5\n\
             ../{NETWORK}\t10.4.1.3\tdefault-{DEAD_ID}\t5\n\
             {NETWORK}/..\t10.4.1.4\tdefault-{DEAD_ID}\t5\n\
             other_network\t10.4.1.5\tdefault-{DEAD_ID}\t5\n\
             {NETWORK}\t10.4.1.6\tdefault-{DEAD_ID}\t5\n"
        );
        let parsed = parse_listing(&output, &swept());
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].address, "10.4.1.6");
    }

    #[test]
    fn a_reservation_matches_a_running_id_regardless_of_case() {
        let upper = DEAD_ID.replace('1', "A");
        let line = format!("{NETWORK}\t10.4.1.2\tdefault-{upper}\t1\n");
        let running = running_container_ids(&format!("{}\n", upper.to_ascii_lowercase()));
        assert!(dead_reservations(parse_listing(&line, &swept()), &running).is_empty());
    }

    #[test]
    fn the_warning_names_project_count_network_address_short_id_and_age() {
        let removed = vec![
            Reservation {
                network: NETWORK.to_string(),
                address: "10.4.1.2".to_string(),
                container_id: DEAD_ID.to_string(),
                age_secs: 3 * 86_400 + 5,
            },
            Reservation {
                network: NETWORK.to_string(),
                address: "10.4.1.3".to_string(),
                container_id: LIVE_ID.to_string(),
                age_secs: 125,
            },
        ];
        let line = removal_warning("acme", &removed).unwrap();
        assert_eq!(
            line,
            "removed 2 dead CNI IP reservation(s) of project acme before starting containers: \
             network speedwave_acme_acme_network address 10.4.1.2 container 111111111111 age 3d; \
             network speedwave_acme_acme_network address 10.4.1.3 container 222222222222 age 2m"
        );
    }

    #[test]
    fn nothing_removed_logs_nothing() {
        assert_eq!(removal_warning("acme", &[]), None);
    }

    #[cfg(unix)]
    mod on_disk {
        use super::*;
        use std::path::Path;

        const OTHER_NETWORK: &str = "speedwave_other_other_network";
        const STOPPED_ID: &str = "3333333333333333333333333333333333333333333333333333333333333333";

        struct Vm {
            dir: tempfile::TempDir,
            running: Vec<&'static str>,
        }

        impl Vm {
            fn new(running: &[&'static str]) -> Self {
                Self {
                    dir: tempfile::tempdir().unwrap(),
                    running: running.to_vec(),
                }
            }

            fn root(&self) -> &str {
                self.dir.path().to_str().unwrap()
            }

            fn reserve(&self, network: &str, file: &str, content: &str) {
                let dir = self.dir.path().join(network);
                std::fs::create_dir_all(&dir).unwrap();
                std::fs::write(dir.join(file), content).unwrap();
            }

            fn reserve_container(&self, network: &str, address: &str, id: &str) {
                self.reserve(network, address, &format!("default-{id}\neth0"));
            }

            fn exists(&self, network: &str, file: &str) -> bool {
                Path::new(self.root()).join(network).join(file).exists()
            }

            fn nerdctl(&self, args: &[&str]) -> anyhow::Result<String> {
                match args {
                    ["network", "inspect", "--mode=native", name] if *name == NETWORK => {
                        Ok(cni_inspect(NETWORK))
                    }
                    ["network", "inspect", "--mode=native", name] => {
                        anyhow::bail!("no network found matching: {name}")
                    }
                    ["ps", "-q", "--no-trunc"] => Ok(self.running.join("\n")),
                    other => panic!("unexpected nerdctl call: {other:?}"),
                }
            }

            fn sweep(&self, candidates: &[&str]) -> anyhow::Result<Vec<Reservation>> {
                let candidates: Vec<String> = candidates.iter().map(|c| c.to_string()).collect();
                remove_dead_in(
                    self.root(),
                    &candidates,
                    &|args| self.nerdctl(args),
                    &run_in_sh,
                )
            }
        }

        fn run_in_sh(command: &str) -> anyhow::Result<String> {
            let out = std::process::Command::new("/bin/sh")
                .arg("-c")
                .arg(command)
                .output()?;
            anyhow::ensure!(
                out.status.success(),
                "sh failed: {}",
                String::from_utf8_lossy(&out.stderr)
            );
            Ok(String::from_utf8_lossy(&out.stdout).into_owned())
        }

        #[test]
        fn a_dead_reservation_is_removed_and_reported() {
            let vm = Vm::new(&[]);
            vm.reserve_container(NETWORK, "10.4.1.2", DEAD_ID);
            let removed = vm.sweep(&[NETWORK]).unwrap();
            assert!(!vm.exists(NETWORK, "10.4.1.2"));
            assert_eq!(removed.len(), 1);
            assert_eq!(removed[0].network, NETWORK);
            assert_eq!(removed[0].address, "10.4.1.2");
            assert_eq!(removed[0].container_id, DEAD_ID);
        }

        #[test]
        fn a_running_containers_reservation_is_kept() {
            let vm = Vm::new(&[LIVE_ID]);
            vm.reserve_container(NETWORK, "10.4.1.3", LIVE_ID);
            vm.reserve_container(NETWORK, "10.4.1.4", DEAD_ID);
            let removed = vm.sweep(&[NETWORK]).unwrap();
            assert!(vm.exists(NETWORK, "10.4.1.3"));
            assert!(!vm.exists(NETWORK, "10.4.1.4"));
            assert_eq!(removed.len(), 1);
        }

        #[test]
        fn a_stopped_containers_reservation_is_removed() {
            let vm = Vm::new(&[LIVE_ID]);
            vm.reserve_container(NETWORK, "10.4.1.5", STOPPED_ID);
            let removed = vm.sweep(&[NETWORK]).unwrap();
            assert!(!vm.exists(NETWORK, "10.4.1.5"));
            assert_eq!(removed[0].container_id, STOPPED_ID);
        }

        #[test]
        fn host_local_helper_files_are_kept() {
            let vm = Vm::new(&[]);
            vm.reserve(NETWORK, "lock", "");
            vm.reserve(NETWORK, "last_reserved_ip.0", "10.4.1.9");
            vm.reserve(NETWORK, "notes.txt", &format!("default-{DEAD_ID}"));
            vm.reserve_container(NETWORK, "10.4.1.6", DEAD_ID);
            vm.sweep(&[NETWORK]).unwrap();
            assert!(vm.exists(NETWORK, "lock"));
            assert!(vm.exists(NETWORK, "last_reserved_ip.0"));
            assert!(vm.exists(NETWORK, "notes.txt"));
            assert!(!vm.exists(NETWORK, "10.4.1.6"));
        }

        #[test]
        fn a_reservation_with_an_unreadable_container_id_is_kept() {
            let vm = Vm::new(&[]);
            vm.reserve(NETWORK, "10.4.1.7", "");
            vm.reserve(NETWORK, "10.4.1.8", "not-a-container-id\neth0");
            let removed = vm.sweep(&[NETWORK]).unwrap();
            assert!(removed.is_empty());
            assert!(vm.exists(NETWORK, "10.4.1.7"));
            assert!(vm.exists(NETWORK, "10.4.1.8"));
        }

        #[test]
        fn first_lines_without_the_namespace_prefix_are_kept() {
            let vm = Vm::new(&[]);
            vm.reserve(NETWORK, "10.4.1.7", &format!("{DEAD_ID}\neth0"));
            vm.reserve(NETWORK, "10.4.1.8", &format!("other-{DEAD_ID}\neth0"));
            let removed = vm.sweep(&[NETWORK]).unwrap();
            assert!(removed.is_empty());
            assert!(vm.exists(NETWORK, "10.4.1.7"));
            assert!(vm.exists(NETWORK, "10.4.1.8"));
        }

        #[test]
        fn another_projects_network_is_untouched() {
            let vm = Vm::new(&[]);
            vm.reserve_container(NETWORK, "10.4.1.2", DEAD_ID);
            vm.reserve_container(OTHER_NETWORK, "10.4.2.2", DEAD_ID);
            vm.sweep(&[NETWORK]).unwrap();
            assert!(vm.exists(OTHER_NETWORK, "10.4.2.2"));
            assert!(!vm.exists(NETWORK, "10.4.1.2"));
        }

        #[test]
        fn a_missing_network_directory_is_not_an_error() {
            let vm = Vm::new(&[]);
            assert!(vm.sweep(&[NETWORK]).unwrap().is_empty());
        }

        #[test]
        fn an_unknown_network_is_skipped() {
            let vm = Vm::new(&[]);
            vm.reserve_container(OTHER_NETWORK, "10.4.2.2", DEAD_ID);
            assert!(vm.sweep(&[OTHER_NETWORK]).unwrap().is_empty());
            assert!(vm.exists(OTHER_NETWORK, "10.4.2.2"));
        }

        #[test]
        fn a_failing_process_listing_removes_nothing() {
            let vm = Vm::new(&[]);
            vm.reserve_container(NETWORK, "10.4.1.2", DEAD_ID);
            let err = remove_dead_in(
                vm.root(),
                &[NETWORK.to_string()],
                &|args| match args {
                    ["ps", ..] => anyhow::bail!("containerd unreachable"),
                    other => vm.nerdctl(other),
                },
                &run_in_sh,
            )
            .unwrap_err();
            assert!(err.to_string().contains("containerd unreachable"));
            assert!(vm.exists(NETWORK, "10.4.1.2"));
        }
    }
}

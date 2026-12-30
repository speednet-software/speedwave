use crate::consts;
use crate::host_mcp_process::probe::{host_bind_address_for_probe, is_pid_alive, probe_tcp};
use crate::plugin::plugin_state_base_in;
use serde::{Deserialize, Serialize};
use speedwave_fs::{validate_project_name, validate_slug};
use std::path::{Path, PathBuf};
use std::time::Duration;

const TOKEN_FILENAME: &str = "bridge-token";
const STATE_PROJECTS_DIR: &str = "projects";
const LOCK_DIR: &str = "plugin-bridge";

/// Storage of one plugin bridge in one project.
#[derive(Debug)]
pub struct BridgeStorage {
    token_path: PathBuf,
    lock_dir: PathBuf,
}

impl BridgeStorage {
    /// File of the persisted auth token.
    pub fn token_path(&self) -> &Path {
        &self.token_path
    }

    /// Directory of the lock file.
    pub fn lock_dir(&self) -> &Path {
        &self.lock_dir
    }
}

pub(crate) struct LiveBridge {
    pub(crate) port: u16,
    pub(crate) auth_token: String,
}

#[derive(Serialize, Deserialize)]
struct BridgeLock {
    pid: u32,
    port: u16,
    #[serde(rename = "ideName")]
    ide_name: String,
    transport: String,
    #[serde(rename = "authToken")]
    auth_token: String,
}

/// Storage of the bridge of `slug` in `project` under `data_dir`.
pub fn bridge_storage(data_dir: &Path, project: &str, slug: &str) -> anyhow::Result<BridgeStorage> {
    validate_project_name(project)?;
    validate_slug(slug)?;
    let state_dir = plugin_state_base_in(data_dir)
        .join(slug)
        .join(STATE_PROJECTS_DIR)
        .join(project);
    Ok(BridgeStorage {
        token_path: state_dir.join(TOKEN_FILENAME),
        lock_dir: lock_root_in(data_dir).join(project).join(slug),
    })
}

/// Body of the lock file of a running bridge of this process.
pub fn lock_body(port: u16, auth_token: &str, display_name: &str) -> serde_json::Value {
    lock_body_of(std::process::id(), port, auth_token, display_name)
}

/// Deletes the bridge state of a project.
pub fn remove_project_bridge_state(project: &str) -> anyhow::Result<()> {
    remove_project_bridge_state_in(consts::data_dir(), project)
}

/// Deletes the state and lock directories of one bridge under `data_dir`.
pub fn remove_bridge_state(data_dir: &Path, project: &str, slug: &str) -> anyhow::Result<()> {
    let storage = bridge_storage(data_dir, project, slug)?;
    let dirs: Vec<PathBuf> = storage
        .token_path()
        .parent()
        .into_iter()
        .chain(std::iter::once(storage.lock_dir()))
        .filter(|dir| is_real_dir_below(data_dir, dir))
        .map(Path::to_path_buf)
        .collect();
    ensure_removed(&dirs, 0)
}

pub(crate) fn live_bridge(data_dir: &Path, project: &str, slug: &str) -> Option<LiveBridge> {
    bridge_storage(data_dir, project, slug)
        .ok()
        .and_then(|storage| {
            live_bridge_in(
                storage.lock_dir(),
                &host_bind_address_for_probe(),
                is_pid_alive,
            )
        })
}

fn lock_body_of(pid: u32, port: u16, auth_token: &str, display_name: &str) -> serde_json::Value {
    let lock = BridgeLock {
        pid,
        port,
        ide_name: display_name.to_string(),
        transport: "ws".to_string(),
        auth_token: auth_token.to_string(),
    };
    serde_json::to_value(&lock).unwrap_or(serde_json::Value::Null)
}

fn live_bridge_in(
    lock_dir: &Path,
    bind_address: &str,
    is_alive: impl Fn(u32) -> bool,
) -> Option<LiveBridge> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(lock_dir)
        .ok()?
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "lock"))
        .collect();
    files.sort();
    files
        .iter()
        .filter_map(|path| read_lock(path))
        .find(|lock| is_alive(lock.pid) && probe_tcp(bind_address, lock.port, 1, Duration::ZERO))
        .map(|lock| LiveBridge {
            port: lock.port,
            auth_token: lock.auth_token,
        })
}

fn read_lock(path: &Path) -> Option<BridgeLock> {
    let is_file = path.symlink_metadata().is_ok_and(|meta| meta.is_file());
    let lock = is_file
        .then(|| std::fs::read(path).ok())
        .flatten()
        .and_then(|bytes| serde_json::from_slice::<BridgeLock>(&bytes).ok());
    lock.filter(|lock| lock.port != 0 && !lock.auth_token.is_empty())
}

pub(crate) fn lock_root_in(data_dir: &Path) -> PathBuf {
    data_dir.join(LOCK_DIR)
}

pub(crate) fn remove_plugin_lock_dirs_in(data_dir: &Path, slug: &str) {
    let projects = std::fs::read_dir(lock_root_in(data_dir))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()));
    for project in projects {
        let lock_dir = project.path().join(slug);
        if is_real_dir_below(data_dir, &lock_dir) {
            let _ = std::fs::remove_dir(&lock_dir);
        }
    }
}

fn remove_project_bridge_state_in(data_dir: &Path, project: &str) -> anyhow::Result<()> {
    validate_project_name(project)?;
    let (dirs, unreadable) = project_bridge_dirs(data_dir, project);
    ensure_removed(&dirs, unreadable)
}

fn ensure_removed(dirs: &[PathBuf], unreadable: usize) -> anyhow::Result<()> {
    let stayed = dirs
        .iter()
        .filter(|dir| std::fs::remove_dir_all(dir).is_err())
        .count()
        + unreadable;
    anyhow::ensure!(
        stayed == 0,
        "{stayed} bridge state directories could not be removed"
    );
    Ok(())
}

fn project_bridge_dirs(data_dir: &Path, project: &str) -> (Vec<PathBuf>, usize) {
    let (entries, unreadable) = match std::fs::read_dir(plugin_state_base_in(data_dir)) {
        Ok(entries) => (entries.flatten().collect(), 0),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (Vec::new(), 0),
        Err(_) => (Vec::new(), 1),
    };
    let state_dirs = entries
        .into_iter()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .map(|entry| entry.path().join(STATE_PROJECTS_DIR).join(project));
    let dirs = std::iter::once(lock_root_in(data_dir).join(project))
        .chain(state_dirs)
        .filter(|dir| is_real_dir_below(data_dir, dir))
        .collect();
    (dirs, unreadable)
}

fn is_real_dir_below(data_dir: &Path, path: &Path) -> bool {
    path.strip_prefix(data_dir).is_ok_and(|below| {
        let mut walked = data_dir.to_path_buf();
        below.components().count() > 0
            && below.components().all(|component| {
                walked.push(component);
                is_real_dir(&walked)
            })
    })
}

fn is_real_dir(path: &Path) -> bool {
    path.symlink_metadata().is_ok_and(|meta| meta.is_dir())
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "test module")]
mod tests {
    use super::*;
    use std::net::TcpListener;

    const LOOPBACK: &str = "127.0.0.1";

    fn plant_state(data_dir: &Path, project: &str, slug: &str) {
        let storage = bridge_storage(data_dir, project, slug).unwrap();
        std::fs::create_dir_all(storage.token_path().parent().unwrap()).unwrap();
        std::fs::write(storage.token_path(), "t").unwrap();
        std::fs::create_dir_all(storage.lock_dir()).unwrap();
        std::fs::write(storage.lock_dir().join("1.lock"), "{}").unwrap();
    }

    fn state_exists(data_dir: &Path, project: &str, slug: &str) -> bool {
        let storage = bridge_storage(data_dir, project, slug).unwrap();
        storage.token_path().exists() || storage.lock_dir().exists()
    }

    fn write_lock(dir: &Path, file: &str, body: &str) {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(dir.join(file), body).unwrap();
    }

    fn lock_body(pid: u32, port: u16, token: &str) -> String {
        lock_body_of(pid, port, token, "Fixture").to_string()
    }

    fn listener() -> (TcpListener, u16) {
        let listener = TcpListener::bind((LOOPBACK, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        (listener, port)
    }

    fn closed_port() -> u16 {
        listener().1
    }

    #[test]
    fn the_storage_of_a_bridge_is_kept_per_project_and_plugin() {
        let data_dir = Path::new("data");

        let storage = bridge_storage(data_dir, "resql", "figma").unwrap();

        assert_eq!(
            storage.token_path(),
            data_dir
                .join("plugin-state")
                .join("figma")
                .join("projects")
                .join("resql")
                .join("bridge-token")
        );
        assert_eq!(
            storage.lock_dir(),
            data_dir.join("plugin-bridge").join("resql").join("figma")
        );
    }

    #[test]
    fn a_name_that_is_not_a_project_or_plugin_name_has_no_storage() {
        let data_dir = Path::new("data");

        assert!(bridge_storage(data_dir, "../x", "figma").is_err());
        assert!(bridge_storage(data_dir, "resql", "../x").is_err());
        assert!(bridge_storage(data_dir, "resql", "a/b").is_err());
        assert!(bridge_storage(data_dir, "", "figma").is_err());
    }

    #[test]
    fn a_live_lock_gives_the_port_and_token_of_its_project_only() {
        let tmp = tempfile::tempdir().unwrap();
        let (_resql_listener, resql_port) = listener();
        let (_speedwave_listener, speedwave_port) = listener();
        for (project, port, token) in [
            ("resql", resql_port, "tok-resql"),
            ("speedwave", speedwave_port, "tok-speedwave"),
        ] {
            let storage = bridge_storage(tmp.path(), project, "figma").unwrap();
            write_lock(
                storage.lock_dir(),
                &format!("{port}.lock"),
                &lock_body(4242, port, token),
            );
        }
        let live = |project: &str| {
            let storage = bridge_storage(tmp.path(), project, "figma").unwrap();
            live_bridge_in(storage.lock_dir(), LOOPBACK, |_| true)
        };

        let resql = live("resql").unwrap();
        let speedwave = live("speedwave").unwrap();

        assert_eq!(
            (resql.port, resql.auth_token.as_str()),
            (resql_port, "tok-resql")
        );
        assert_eq!(
            (speedwave.port, speedwave.auth_token.as_str()),
            (speedwave_port, "tok-speedwave")
        );
        assert!(live("presale").is_none());
    }

    #[test]
    fn the_lock_body_a_bridge_writes_is_the_one_the_reader_accepts() {
        let tmp = tempfile::tempdir().unwrap();
        let (_listener, port) = listener();
        let body = super::lock_body(port, "tok", "Figma");
        write_lock(tmp.path(), "1.lock", &body.to_string());

        let bridge = live_bridge_in(tmp.path(), LOOPBACK, |pid| pid == std::process::id()).unwrap();

        assert_eq!((bridge.port, bridge.auth_token.as_str()), (port, "tok"));
        assert_eq!(body["ideName"], "Figma");
    }

    #[test]
    fn a_lock_of_a_dead_process_gives_no_bridge() {
        let tmp = tempfile::tempdir().unwrap();
        let (_listener, port) = listener();
        write_lock(tmp.path(), "1.lock", &lock_body(4242, port, "tok"));

        assert!(live_bridge_in(tmp.path(), LOOPBACK, |_| false).is_none());
    }

    #[test]
    fn a_lock_of_a_live_process_whose_port_is_closed_gives_no_bridge() {
        let tmp = tempfile::tempdir().unwrap();
        write_lock(
            tmp.path(),
            "1.lock",
            &lock_body(std::process::id(), closed_port(), "tok"),
        );

        assert!(live_bridge_in(tmp.path(), LOOPBACK, is_pid_alive).is_none());
    }

    #[test]
    fn a_lock_of_a_live_process_with_a_listening_port_gives_the_bridge() {
        let tmp = tempfile::tempdir().unwrap();
        let (_listener, port) = listener();
        write_lock(
            tmp.path(),
            "1.lock",
            &lock_body(std::process::id(), port, "tok"),
        );

        let bridge = live_bridge_in(tmp.path(), LOOPBACK, is_pid_alive).unwrap();

        assert_eq!(bridge.port, port);
    }

    #[test]
    fn the_first_live_lock_wins_over_a_dead_one() {
        let tmp = tempfile::tempdir().unwrap();
        let (_first, first_port) = listener();
        let (_second, second_port) = listener();
        write_lock(tmp.path(), "a.lock", &lock_body(1, first_port, "dead"));
        write_lock(tmp.path(), "b.lock", &lock_body(2, second_port, "live"));

        let bridge = live_bridge_in(tmp.path(), LOOPBACK, |pid| pid == 2).unwrap();

        assert_eq!(bridge.port, second_port);
    }

    #[test]
    fn a_malformed_or_incomplete_lock_gives_no_bridge() {
        let tmp = tempfile::tempdir().unwrap();
        let (_listener, port) = listener();
        write_lock(tmp.path(), "1.lock", "not json");
        write_lock(tmp.path(), "2.lock", &lock_body(4242, 0, "tok"));
        write_lock(tmp.path(), "3.lock", &lock_body(4242, port, ""));
        write_lock(tmp.path(), "4.txt", &lock_body(4242, port, "tok"));

        assert!(live_bridge_in(tmp.path(), LOOPBACK, |_| true).is_none());
    }

    #[cfg(unix)]
    #[test]
    fn a_symlinked_lock_gives_no_bridge() {
        let tmp = tempfile::tempdir().unwrap();
        let (_listener, port) = listener();
        let real = tmp.path().join("real");
        write_lock(&real, "1.lock", &lock_body(4242, port, "tok"));
        let dir = tmp.path().join("locks");
        std::fs::create_dir_all(&dir).unwrap();
        std::os::unix::fs::symlink(real.join("1.lock"), dir.join("1.lock")).unwrap();

        assert!(live_bridge_in(&dir, LOOPBACK, |_| true).is_none());
    }

    #[test]
    fn removing_a_project_deletes_its_bridge_state_of_every_plugin_and_keeps_the_others() {
        let tmp = tempfile::tempdir().unwrap();
        for slug in ["figma", "other"] {
            plant_state(tmp.path(), "resql", slug);
            plant_state(tmp.path(), "speedwave", slug);
        }

        remove_project_bridge_state_in(tmp.path(), "resql").unwrap();

        for slug in ["figma", "other"] {
            assert!(!state_exists(tmp.path(), "resql", slug));
            assert!(state_exists(tmp.path(), "speedwave", slug));
        }
    }

    #[test]
    fn removing_one_bridge_deletes_its_token_and_lock_and_keeps_the_others() {
        let tmp = tempfile::tempdir().unwrap();
        plant_state(tmp.path(), "resql", "figma");
        plant_state(tmp.path(), "resql", "other");
        plant_state(tmp.path(), "speedwave", "figma");

        remove_bridge_state(tmp.path(), "resql", "figma").unwrap();

        assert!(!state_exists(tmp.path(), "resql", "figma"));
        assert!(state_exists(tmp.path(), "resql", "other"));
        assert!(state_exists(tmp.path(), "speedwave", "figma"));
    }

    #[test]
    fn removing_one_bridge_that_has_no_state_succeeds_and_refuses_a_bad_name() {
        let tmp = tempfile::tempdir().unwrap();

        remove_bridge_state(tmp.path(), "resql", "figma").unwrap();

        assert!(remove_bridge_state(tmp.path(), "../x", "figma").is_err());
        assert!(remove_bridge_state(tmp.path(), "resql", "../x").is_err());
    }

    #[test]
    fn removing_a_project_without_bridge_state_succeeds() {
        let tmp = tempfile::tempdir().unwrap();

        remove_project_bridge_state_in(tmp.path(), "resql").unwrap();
    }

    #[test]
    fn removing_a_project_refuses_a_name_that_is_not_a_project_name() {
        let tmp = tempfile::tempdir().unwrap();

        assert!(remove_project_bridge_state_in(tmp.path(), "../escape").is_err());
    }

    #[cfg(unix)]
    #[test]
    fn removing_a_project_does_not_follow_a_symlinked_plugin_state_entry() {
        let tmp = tempfile::tempdir().unwrap();
        let outside = tmp.path().join("outside");
        let victim = outside.join("projects").join("resql");
        std::fs::create_dir_all(&victim).unwrap();
        std::fs::write(victim.join("keep"), "x").unwrap();
        let state = tmp.path().join("data").join("plugin-state");
        std::fs::create_dir_all(&state).unwrap();
        std::os::unix::fs::symlink(&outside, state.join("linked")).unwrap();
        plant_state(&tmp.path().join("data"), "resql", "figma");

        remove_project_bridge_state_in(&tmp.path().join("data"), "resql").unwrap();

        assert!(victim.join("keep").exists());
        assert!(!state_exists(&tmp.path().join("data"), "resql", "figma"));
    }

    #[cfg(unix)]
    #[test]
    fn removing_a_project_tries_every_directory_and_counts_the_ones_that_stayed() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        plant_state(tmp.path(), "resql", "figma");
        plant_state(tmp.path(), "resql", "other");
        let locked = plugin_state_base_in(tmp.path())
            .join("figma")
            .join("projects");
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o500)).unwrap();

        let result = remove_project_bridge_state_in(tmp.path(), "resql");

        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(
            result.unwrap_err().to_string(),
            "1 bridge state directories could not be removed"
        );
        assert!(!state_exists(tmp.path(), "resql", "other"));
    }

    #[cfg(unix)]
    #[test]
    fn removing_one_bridge_does_not_follow_a_symlinked_parent_directory() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().join("data");
        let outside = tmp.path().join("outside");
        let victim = outside.join("resql");
        std::fs::create_dir_all(&victim).unwrap();
        std::fs::write(victim.join("keep"), "x").unwrap();
        let state = plugin_state_base_in(&data).join("figma");
        std::fs::create_dir_all(&state).unwrap();
        std::os::unix::fs::symlink(&outside, state.join(STATE_PROJECTS_DIR)).unwrap();
        let locked = outside.join("locks");
        std::fs::create_dir_all(locked.join("figma")).unwrap();
        std::fs::create_dir_all(data.join(LOCK_DIR)).unwrap();
        std::os::unix::fs::symlink(&locked, data.join(LOCK_DIR).join("resql")).unwrap();

        remove_bridge_state(&data, "resql", "figma").unwrap();

        assert!(victim.join("keep").exists());
        assert!(locked.join("figma").exists());
    }

    #[cfg(unix)]
    #[test]
    fn removing_one_bridge_does_not_follow_a_symlinked_plugin_directory() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().join("data");
        let outside = tmp.path().join("outside");
        let victim = outside.join(STATE_PROJECTS_DIR).join("resql");
        std::fs::create_dir_all(&victim).unwrap();
        std::fs::write(victim.join("keep"), "x").unwrap();
        let state = plugin_state_base_in(&data);
        std::fs::create_dir_all(&state).unwrap();
        std::os::unix::fs::symlink(&outside, state.join("figma")).unwrap();

        remove_bridge_state(&data, "resql", "figma").unwrap();

        assert!(victim.join("keep").exists());
    }

    #[cfg(unix)]
    #[test]
    fn removing_one_bridge_does_not_follow_a_symlinked_lock_root() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().join("data");
        let outside = tmp.path().join("outside");
        let victim = outside.join("resql").join("figma");
        std::fs::create_dir_all(&victim).unwrap();
        std::fs::write(victim.join("keep"), "x").unwrap();
        std::fs::create_dir_all(&data).unwrap();
        std::os::unix::fs::symlink(&outside, data.join(LOCK_DIR)).unwrap();

        remove_bridge_state(&data, "resql", "figma").unwrap();

        assert!(victim.join("keep").exists());
    }

    #[cfg(unix)]
    #[test]
    fn removing_a_project_does_not_follow_a_symlinked_state_root() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().join("data");
        let outside = tmp.path().join("outside");
        let victim = outside.join("figma").join(STATE_PROJECTS_DIR).join("resql");
        std::fs::create_dir_all(&victim).unwrap();
        std::fs::write(victim.join("keep"), "x").unwrap();
        std::fs::create_dir_all(&data).unwrap();
        std::os::unix::fs::symlink(&outside, plugin_state_base_in(&data)).unwrap();

        remove_project_bridge_state_in(&data, "resql").unwrap();

        assert!(victim.join("keep").exists());
    }

    #[cfg(unix)]
    #[test]
    fn removing_the_lock_directories_of_a_plugin_does_not_follow_a_symlinked_lock_root() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().join("data");
        let outside = tmp.path().join("outside");
        let victim = outside.join("resql").join("figma");
        std::fs::create_dir_all(&victim).unwrap();
        std::fs::create_dir_all(&data).unwrap();
        std::os::unix::fs::symlink(&outside, data.join(LOCK_DIR)).unwrap();

        remove_plugin_lock_dirs_in(&data, "figma");

        assert!(victim.exists());
    }

    #[test]
    fn a_directory_counts_as_real_only_strictly_below_the_data_directory() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().join("data");
        let inside = data.join("a").join("b");
        std::fs::create_dir_all(&inside).unwrap();
        std::fs::write(data.join("file"), "x").unwrap();

        assert!(is_real_dir_below(&data, &inside));
        assert!(!is_real_dir_below(&data, &data));
        assert!(!is_real_dir_below(&data, tmp.path()));
        assert!(!is_real_dir_below(&data, &data.join("file")));
        assert!(!is_real_dir_below(&data, &data.join("a").join("missing")));
    }

    #[test]
    fn removing_the_lock_directories_of_a_plugin_keeps_other_plugins_and_non_empty_ones() {
        let tmp = tempfile::tempdir().unwrap();
        let lock_root = tmp.path().join(LOCK_DIR);
        for dir in [
            "resql/figma",
            "speedwave/figma",
            "resql/other",
            "busy/figma",
        ] {
            std::fs::create_dir_all(lock_root.join(dir)).unwrap();
        }
        std::fs::write(lock_root.join("busy/figma/1.lock"), "{}").unwrap();

        remove_plugin_lock_dirs_in(tmp.path(), "figma");

        assert!(!lock_root.join("resql/figma").exists());
        assert!(!lock_root.join("speedwave/figma").exists());
        assert!(lock_root.join("resql/other").exists());
        assert!(lock_root.join("busy/figma/1.lock").exists());
    }

    #[test]
    fn removing_the_lock_directories_of_a_plugin_without_any_succeeds() {
        let tmp = tempfile::tempdir().unwrap();

        remove_plugin_lock_dirs_in(tmp.path(), "figma");
    }
}

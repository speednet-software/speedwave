use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use serde::Deserialize;

const HOST_SUBDIR: &str = "host";
const BROWSER_SUBDIR: &str = "browser";
const BRIDGE_LOCK_SUBDIR: &str = "browser-bridge";

pub(crate) struct BridgeLock {
    pub(crate) addr: SocketAddr,
    pub(crate) token: String,
}

#[derive(Deserialize)]
struct LockBody {
    addr: IpAddr,
    port: u16,
    token: String,
}

pub(crate) fn data_dir_from_exe(exe: &Path) -> Option<PathBuf> {
    let host = exe.parent()?;
    let browser = host.parent()?;
    let named = |dir: &Path, name: &str| dir.file_name().is_some_and(|n| n == name);
    if !named(host, HOST_SUBDIR) || !named(browser, BROWSER_SUBDIR) {
        return None;
    }
    browser.parent().map(Path::to_path_buf)
}

pub(crate) fn bridge_lock_dir(data_dir: &Path) -> PathBuf {
    data_dir.join(BRIDGE_LOCK_SUBDIR)
}

pub(crate) fn first_live<T>(
    lock_dir: &Path,
    connect: impl FnMut(&BridgeLock) -> Option<T>,
) -> Option<T> {
    newest_first(lock_dir).iter().find_map(connect)
}

fn newest_first(lock_dir: &Path) -> Vec<BridgeLock> {
    let Ok(entries) = std::fs::read_dir(lock_dir) else {
        return Vec::new();
    };
    let mut locks: Vec<(SystemTime, BridgeLock)> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "lock"))
        .filter_map(|path| read_lock(&path))
        .collect();
    locks.sort_by(|a, b| b.0.cmp(&a.0));
    locks.into_iter().map(|(_, lock)| lock).collect()
}

fn read_lock(path: &Path) -> Option<(SystemTime, BridgeLock)> {
    let modified = std::fs::metadata(path).ok()?.modified().ok()?;
    let body: LockBody = serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()?;
    if !body.addr.is_loopback() || body.port == 0 || body.token.is_empty() {
        return None;
    }
    Some((
        modified,
        BridgeLock {
            addr: SocketAddr::new(body.addr, body.port),
            token: body.token,
        },
    ))
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "test assertions may unwrap freely")]
mod tests {
    use super::*;
    use std::time::Duration;

    fn write_lock(dir: &Path, name: &str, body: &str, age: Duration) {
        let path = dir.join(name);
        std::fs::write(&path, body).unwrap();
        let file = std::fs::File::options().write(true).open(&path).unwrap();
        file.set_modified(SystemTime::now() - age).unwrap();
    }

    fn lock_json(addr: &str, port: u16, token: &str) -> String {
        format!(r#"{{"addr":"{addr}","port":{port},"token":"{token}"}}"#)
    }

    #[test]
    fn the_data_dir_is_two_levels_above_the_host_directory() {
        let data_dir = PathBuf::from("/Users/a/.speedwave");
        let exe = data_dir
            .join("browser")
            .join("host")
            .join("speedwave-browser-host");
        assert_eq!(data_dir_from_exe(&exe), Some(data_dir.clone()));
        let exe = data_dir
            .join("browser")
            .join("host")
            .join("speedwave-browser-host.exe");
        assert_eq!(data_dir_from_exe(&exe), Some(data_dir));
    }

    #[test]
    fn an_exe_outside_the_browser_host_directory_has_no_data_dir() {
        for exe in [
            "/Applications/Speedwave.app/Contents/MacOS/speedwave-browser-host",
            "/d/browser/hosts/speedwave-browser-host",
            "/d/browsers/host/speedwave-browser-host",
            "/speedwave-browser-host",
            "speedwave-browser-host",
        ] {
            assert_eq!(data_dir_from_exe(Path::new(exe)), None, "{exe}");
        }
    }

    #[test]
    fn the_bridge_locks_live_in_browser_bridge() {
        assert_eq!(
            bridge_lock_dir(Path::new("/d")),
            Path::new("/d").join("browser-bridge")
        );
    }

    #[test]
    fn the_newest_lock_is_tried_first_and_a_dead_one_is_skipped() {
        let dir = tempfile::tempdir().unwrap();
        write_lock(
            dir.path(),
            "1.lock",
            &lock_json("::1", 1, "old"),
            Duration::from_secs(60),
        );
        write_lock(
            dir.path(),
            "2.lock",
            &lock_json("127.0.0.1", 2, "new"),
            Duration::ZERO,
        );
        write_lock(
            dir.path(),
            "3.lock",
            &lock_json("::1", 3, "mid"),
            Duration::from_secs(30),
        );

        let mut tried = Vec::new();
        let chosen = first_live(dir.path(), |lock| {
            tried.push(lock.addr.port());
            (lock.addr.port() != 2).then(|| lock.token.clone())
        });
        assert_eq!(tried, [2, 3]);
        assert_eq!(chosen.as_deref(), Some("mid"));
    }

    #[test]
    fn unusable_locks_are_never_tried() {
        let dir = tempfile::tempdir().unwrap();
        for (name, body) in [
            ("a.lock", lock_json("192.0.2.1", 4, "t")),
            ("b.lock", lock_json("::1", 0, "t")),
            ("c.lock", lock_json("::1", 5, "")),
            ("d.lock", "{not json".to_string()),
            ("e.lock", r#"{"port":6,"token":"t"}"#.to_string()),
            ("f.json", lock_json("::1", 7, "t")),
        ] {
            write_lock(dir.path(), name, &body, Duration::ZERO);
        }
        let mut tried = 0;
        let chosen: Option<()> = first_live(dir.path(), |_| {
            tried += 1;
            None
        });
        assert_eq!(tried, 0);
        assert!(chosen.is_none());
    }

    #[test]
    fn a_missing_lock_directory_has_no_lock() {
        let dir = tempfile::tempdir().unwrap();
        let chosen: Option<()> = first_live(&dir.path().join("absent"), |_| Some(()));
        assert!(chosen.is_none());
    }
}

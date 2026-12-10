use std::path::{Path, PathBuf};

use serde_json::{json, Value};
use speedwave_browser_protocol::{
    ALLOWED_EXTENSION_IDS, HOST_BINARY, HOST_SUBDIR, NATIVE_HOST_NAME,
};

const DESCRIPTION: &str = "Speedwave Desktop browser channel";
#[cfg(target_os = "macos")]
const MACOS_MANIFEST_DIR: &str = "Library/Application Support/Google/Chrome/NativeMessagingHosts";

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Registration {
    Registered,
    HostMissing,
}

pub(super) fn register(browser_dir: &Path) {
    let Some(exe_dir) = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf))
    else {
        log::warn!("browser native host not registered: the Desktop executable path is unknown");
        return;
    };
    let Some(manifest_path) = manifest_location(browser_dir) else {
        log::warn!("browser native host not registered: no home directory");
        return;
    };
    match register_in(&exe_dir, browser_dir, &manifest_path, register_manifest) {
        Ok(Registration::Registered) => log::info!("browser native host registered"),
        Ok(Registration::HostMissing) => log::warn!(
            "browser native host binary {} is not next to the Desktop executable; \
             the extension cannot connect until it is",
            host_binary()
        ),
        Err(e) => log::warn!("browser native host registration failed: {e}"),
    }
}

pub(super) fn register_in(
    exe_dir: &Path,
    browser_dir: &Path,
    manifest_path: &Path,
    register_manifest: impl Fn(&Path) -> Result<(), String>,
) -> Result<Registration, String> {
    let source = exe_dir.join(host_binary());
    if !source.is_file() {
        return Ok(Registration::HostMissing);
    }
    let host_dir = browser_dir.join(HOST_SUBDIR);
    speedwave_fs::ensure_owner_only_dir(&host_dir)
        .map_err(|_| "creating the host directory failed".to_string())?;
    let host = host_dir.join(host_binary());
    if let Err(e) = copy_if_changed(&source, &host) {
        if !host.is_file() {
            return Err(e);
        }
        log::warn!("browser native host copy kept the previous binary: {e}");
    }
    if let Some(dir) = manifest_path.parent() {
        std::fs::create_dir_all(dir)
            .map_err(|e| format!("creating the manifest directory failed ({:?})", e.kind()))?;
    }
    let text = serde_json::to_string_pretty(&manifest(&host)).map_err(|e| e.to_string())?;
    speedwave_fs::write_restricted_file_atomic(manifest_path, &text)
        .map_err(|_| "writing the manifest failed".to_string())?;
    register_manifest(manifest_path)?;
    Ok(Registration::Registered)
}

fn host_binary() -> String {
    format!("{HOST_BINARY}{}", std::env::consts::EXE_SUFFIX)
}

fn manifest(host: &Path) -> Value {
    let origins: Vec<String> = ALLOWED_EXTENSION_IDS
        .iter()
        .map(|id| format!("chrome-extension://{id}/"))
        .collect();
    json!({
        "name": NATIVE_HOST_NAME,
        "description": DESCRIPTION,
        "path": host.to_string_lossy(),
        "type": "stdio",
        "allowed_origins": origins,
    })
}

fn manifest_file_name() -> String {
    format!("{NATIVE_HOST_NAME}.json")
}

#[cfg(target_os = "macos")]
fn manifest_location(_browser_dir: &Path) -> Option<PathBuf> {
    dirs::home_dir().map(|home| macos_manifest_path(&home))
}

#[cfg(not(target_os = "macos"))]
fn manifest_location(browser_dir: &Path) -> Option<PathBuf> {
    Some(browser_dir.join(HOST_SUBDIR).join(manifest_file_name()))
}

#[cfg(target_os = "macos")]
fn macos_manifest_path(home: &Path) -> PathBuf {
    home.join(MACOS_MANIFEST_DIR).join(manifest_file_name())
}

#[cfg(windows)]
fn register_manifest(manifest_path: &Path) -> Result<(), String> {
    super::registry::set_native_host_manifest(NATIVE_HOST_NAME, manifest_path)
}

#[cfg(not(windows))]
fn register_manifest(_manifest_path: &Path) -> Result<(), String> {
    Ok(())
}

fn copy_if_changed(source: &Path, target: &Path) -> Result<(), String> {
    let same = match (std::fs::read(source), std::fs::read(target)) {
        (Ok(a), Ok(b)) => a == b,
        (Err(e), _) => return Err(format!("reading the host binary failed ({:?})", e.kind())),
        (Ok(_), Err(_)) => false,
    };
    if same {
        return Ok(());
    }
    std::fs::copy(source, target)
        .map(|_| ())
        .map_err(|e| format!("copying the host binary failed ({:?})", e.kind()))
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "test assertions may unwrap freely")]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[test]
    fn the_manifest_names_the_host_the_copy_and_the_dev_extension() {
        let value = manifest(Path::new("/data/browser/host/speedwave-browser-host"));
        assert_eq!(
            value,
            json!({
                "name": "dev.speedwave.browser",
                "description": DESCRIPTION,
                "path": "/data/browser/host/speedwave-browser-host",
                "type": "stdio",
                "allowed_origins": ["chrome-extension://idfhaokoogcmdgjaippibfcflfaoafda/"],
            })
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn the_macos_manifest_goes_to_chrome_native_messaging_hosts() {
        assert_eq!(
            macos_manifest_path(Path::new("/Users/a")),
            Path::new(
                "/Users/a/Library/Application Support/Google/Chrome/NativeMessagingHosts/dev.speedwave.browser.json"
            )
        );
    }

    #[cfg(windows)]
    #[test]
    fn the_windows_manifest_stays_next_to_the_host_copy() {
        assert_eq!(
            manifest_location(Path::new(r"C:\Users\a\.speedwave\browser")).unwrap(),
            Path::new(r"C:\Users\a\.speedwave\browser\host\dev.speedwave.browser.json")
        );
    }

    #[test]
    fn a_missing_host_binary_registers_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let manifest_path = tmp.path().join("manifests/dev.speedwave.browser.json");
        let calls = RefCell::new(0);
        let outcome = register_in(
            &tmp.path().join("exe"),
            &tmp.path().join("browser"),
            &manifest_path,
            |_| {
                *calls.borrow_mut() += 1;
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(outcome, Registration::HostMissing);
        assert!(!manifest_path.exists());
        assert_eq!(*calls.borrow(), 0);
    }

    #[test]
    fn registration_copies_the_host_writes_the_manifest_and_registers_it() {
        let tmp = tempfile::tempdir().unwrap();
        let exe = tmp.path().join("exe");
        std::fs::create_dir_all(&exe).unwrap();
        std::fs::write(exe.join(host_binary()), b"host v1").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(
                exe.join(host_binary()),
                std::fs::Permissions::from_mode(0o755),
            )
            .unwrap();
        }
        let browser = tmp.path().join("browser");
        let manifest_path = tmp.path().join("manifests/dev.speedwave.browser.json");
        let registered = RefCell::new(Vec::new());
        let register = |path: &Path| {
            registered.borrow_mut().push(path.to_path_buf());
            Ok(())
        };
        assert_eq!(
            register_in(&exe, &browser, &manifest_path, register).unwrap(),
            Registration::Registered
        );
        let copy = browser.join("host").join(host_binary());
        assert_eq!(std::fs::read(&copy).unwrap(), b"host v1");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&copy).unwrap().permissions().mode();
            assert_eq!(mode & 0o100, 0o100, "the copy stays executable");
        }
        let written: Value =
            serde_json::from_str(&std::fs::read_to_string(&manifest_path).unwrap()).unwrap();
        assert_eq!(written["path"], copy.to_string_lossy().as_ref());
        assert_eq!(*registered.borrow(), vec![manifest_path.clone()]);

        std::fs::write(exe.join(host_binary()), b"host v2").unwrap();
        register_in(&exe, &browser, &manifest_path, register).unwrap();
        assert_eq!(std::fs::read(&copy).unwrap(), b"host v2");
    }

    #[test]
    fn a_registry_failure_is_reported() {
        let tmp = tempfile::tempdir().unwrap();
        let exe = tmp.path().join("exe");
        std::fs::create_dir_all(&exe).unwrap();
        std::fs::write(exe.join(host_binary()), b"host").unwrap();
        let err = register_in(
            &exe,
            &tmp.path().join("browser"),
            &tmp.path().join("m/dev.speedwave.browser.json"),
            |_| Err("registry refused".into()),
        )
        .unwrap_err();
        assert_eq!(err, "registry refused");
    }
}

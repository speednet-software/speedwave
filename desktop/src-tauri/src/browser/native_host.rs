use std::path::{Path, PathBuf};

use serde_json::{json, Value};
use speedwave_browser_protocol::{
    ALLOWED_EXTENSION_IDS, HOST_BINARY, HOST_SUBDIR, NATIVE_HOST_NAME, UNPACKED_EXTENSION_ID,
};
use speedwave_runtime::api::consts;

const DESCRIPTION: &str = "Speedwave Desktop browser channel";
const RESOURCE_SUBDIR: &str = "browser-host";
#[cfg(target_os = "macos")]
const MACOS_MANIFEST_DIR: &str = "Library/Application Support/Google/Chrome/NativeMessagingHosts";
#[cfg(unix)]
const QUARANTINE: &str = "com.apple.quarantine";

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Registration {
    Registered,
    HostMissing,
}

pub(super) fn register(browser_dir: &Path) {
    let Some(manifest_path) = manifest_location(browser_dir) else {
        log::warn!("browser native host not registered: no home directory");
        return;
    };
    let sources = host_sources(
        std::env::var_os(consts::BUNDLE_RESOURCES_ENV).map(PathBuf::from),
        std::env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(Path::to_path_buf)),
    );
    match register_in(&sources, browser_dir, &manifest_path, register_manifest) {
        Ok(Registration::Registered) => log::info!("browser native host registered"),
        Ok(Registration::HostMissing) => log::warn!(
            "browser native host binary {} is not in the Desktop resources; \
             the extension cannot connect until it is",
            host_binary()
        ),
        Err(e) => log::warn!("browser native host registration failed: {e}"),
    }
}

pub(super) fn register_in(
    sources: &[PathBuf],
    browser_dir: &Path,
    manifest_path: &Path,
    register_manifest: impl Fn(&Path) -> Result<(), String>,
) -> Result<Registration, String> {
    let Some(source) = sources.iter().find(|path| path.is_file()) else {
        return Ok(Registration::HostMissing);
    };
    let host_dir = browser_dir.join(HOST_SUBDIR);
    speedwave_fs::ensure_owner_only_dir(&host_dir)
        .map_err(|_| "creating the host directory failed".to_string())?;
    speedwave_fs::sweep_stale_atomic_write_temp_files(&host_dir);
    let host = host_dir.join(host_binary());
    if let Err(e) = install_host(source, &host, &|from, to| std::fs::rename(from, to)) {
        if !host.is_file() {
            return Err(e);
        }
        log::warn!("browser native host update failed, the previous binary stays: {e}");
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

pub(super) fn unregister(browser_dir: &Path) {
    let Some(manifest_path) = manifest_location(browser_dir) else {
        return;
    };
    match unregister_in(browser_dir, &manifest_path, unregister_manifest) {
        Ok(true) => log::info!("browser native host unregistered"),
        Ok(false) => {}
        Err(e) => log::warn!("browser native host unregistration failed: {e}"),
    }
}

pub(super) fn unregister_in(
    browser_dir: &Path,
    manifest_path: &Path,
    unregister_manifest: impl Fn(&Path) -> Result<(), String>,
) -> Result<bool, String> {
    let host = browser_dir.join(HOST_SUBDIR).join(host_binary());
    if !manifest_names(manifest_path, &host) {
        return Ok(false);
    }
    unregister_manifest(manifest_path)?;
    match std::fs::remove_file(manifest_path) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(true),
        Err(e) => Err(format!("removing the manifest failed ({:?})", e.kind())),
    }
}

pub(super) fn is_unpacked_origin(origin: &str) -> bool {
    origin == extension_origin(UNPACKED_EXTENSION_ID)
}

fn host_sources(resources: Option<PathBuf>, exe_dir: Option<PathBuf>) -> Vec<PathBuf> {
    resources
        .into_iter()
        .chain(exe_dir)
        .map(|dir| dir.join(RESOURCE_SUBDIR).join(host_binary()))
        .collect()
}

fn install_host(
    source: &Path,
    host: &Path,
    rename: &impl Fn(&Path, &Path) -> std::io::Result<()>,
) -> Result<(), String> {
    let unchanged = match (std::fs::read(source), std::fs::read(host)) {
        (Ok(a), Ok(b)) => a == b,
        (Err(e), _) => return Err(format!("reading the host binary failed ({:?})", e.kind())),
        (Ok(_), Err(_)) => false,
    };
    if unchanged {
        return prepare(host);
    }
    let staged = speedwave_fs::atomic_write_temp_path(host);
    let installed = std::fs::copy(source, &staged)
        .map_err(|e| format!("copying the host binary failed ({:?})", e.kind()))
        .and_then(|_| prepare(&staged))
        .and_then(|()| replace(&staged, host, rename));
    if installed.is_err() {
        let _ = std::fs::remove_file(&staged);
    }
    installed
}

#[cfg(unix)]
fn prepare(path: &Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(
        path,
        std::fs::Permissions::from_mode(speedwave_fs::OWNER_ONLY_DIR_MODE),
    )
    .map_err(|e| format!("making the host binary executable failed ({:?})", e.kind()))?;
    let removed = speedwave_fs::remove_extended_attribute(path, QUARANTINE)
        .map_err(|e| format!("removing the quarantine attribute failed ({:?})", e.kind()))?;
    if removed {
        log::info!("removed the quarantine attribute from the browser native host");
    }
    Ok(())
}

#[cfg(windows)]
fn prepare(_path: &Path) -> Result<(), String> {
    Ok(())
}

fn replace(
    staged: &Path,
    host: &Path,
    rename: &impl Fn(&Path, &Path) -> std::io::Result<()>,
) -> Result<(), String> {
    let Err(first) = rename(staged, host) else {
        return Ok(());
    };
    if !host.is_file() {
        return Err(format!(
            "replacing the host binary failed ({:?})",
            first.kind()
        ));
    }
    let aside = speedwave_fs::atomic_write_temp_path(host);
    rename(host, &aside).map_err(|e| {
        format!(
            "replacing the host binary failed ({:?}), moving it aside failed ({:?})",
            first.kind(),
            e.kind()
        )
    })?;
    if let Err(e) = rename(staged, host) {
        let _ = rename(&aside, host);
        return Err(format!("replacing the host binary failed ({:?})", e.kind()));
    }
    let _ = std::fs::remove_file(&aside);
    Ok(())
}

fn host_binary() -> String {
    format!("{HOST_BINARY}{}", std::env::consts::EXE_SUFFIX)
}

fn extension_origin(id: &str) -> String {
    format!("chrome-extension://{id}/")
}

fn manifest(host: &Path) -> Value {
    let origins: Vec<String> = ALLOWED_EXTENSION_IDS
        .iter()
        .map(|id| extension_origin(id))
        .collect();
    json!({
        "name": NATIVE_HOST_NAME,
        "description": DESCRIPTION,
        "path": host.to_string_lossy(),
        "type": "stdio",
        "allowed_origins": origins,
    })
}

fn manifest_names(manifest_path: &Path, host: &Path) -> bool {
    std::fs::read_to_string(manifest_path)
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .is_some_and(|value| value["path"].as_str() == Some(host.to_string_lossy().as_ref()))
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

#[cfg(windows)]
fn unregister_manifest(manifest_path: &Path) -> Result<(), String> {
    super::registry::remove_native_host_manifest(NATIVE_HOST_NAME, manifest_path)
}

#[cfg(not(windows))]
fn unregister_manifest(_manifest_path: &Path) -> Result<(), String> {
    Ok(())
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "test assertions may unwrap freely")]
mod tests {
    use super::*;
    use std::cell::RefCell;

    fn bundled(dir: &Path, content: &[u8]) -> Vec<PathBuf> {
        let source = dir.join(RESOURCE_SUBDIR).join(host_binary());
        std::fs::create_dir_all(source.parent().unwrap()).unwrap();
        std::fs::write(&source, content).unwrap();
        vec![source]
    }

    fn registered(tmp: &Path) -> (PathBuf, PathBuf) {
        let browser = tmp.join("browser");
        let manifest_path = tmp.join("manifests/dev.speedwave.browser.json");
        let sources = bundled(&tmp.join("resources"), b"host");
        register_in(&sources, &browser, &manifest_path, |_| Ok(())).unwrap();
        (browser, manifest_path)
    }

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

    #[test]
    fn only_the_origin_of_the_unpacked_build_counts_as_unpacked() {
        assert!(is_unpacked_origin(
            "chrome-extension://idfhaokoogcmdgjaippibfcflfaoafda/"
        ));
        assert!(!is_unpacked_origin(
            "chrome-extension://idfhaokoogcmdgjaippibfcflfaoafda"
        ));
        assert!(!is_unpacked_origin(
            "chrome-extension://aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa/"
        ));
    }

    #[test]
    fn the_host_comes_from_the_resources_first_then_from_next_to_the_executable() {
        assert_eq!(
            host_sources(Some(PathBuf::from("/res")), Some(PathBuf::from("/exe"))),
            vec![
                Path::new("/res").join("browser-host").join(host_binary()),
                Path::new("/exe").join("browser-host").join(host_binary()),
            ]
        );
        assert_eq!(
            host_sources(None, Some(PathBuf::from("/exe"))),
            vec![Path::new("/exe").join("browser-host").join(host_binary())]
        );
    }

    #[test]
    fn the_resource_path_is_a_required_bundled_asset_on_macos_and_windows() {
        for (os, binary) in [
            ("macos", HOST_BINARY.to_string()),
            ("windows", format!("{HOST_BINARY}.exe")),
        ] {
            let expected = format!("{RESOURCE_SUBDIR}/{binary}");
            let assets = speedwave_runtime::api::bundle::required_bundled_assets(os).unwrap();
            assert!(
                assets.iter().any(|asset| asset.path == expected),
                "{os}: {expected}"
            );
        }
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
            &[tmp.path().join("resources/browser-host/missing")],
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
        let sources = bundled(&tmp.path().join("resources"), b"host v1");
        let browser = tmp.path().join("browser");
        let manifest_path = tmp.path().join("manifests/dev.speedwave.browser.json");
        let registered = RefCell::new(Vec::new());
        let register = |path: &Path| {
            registered.borrow_mut().push(path.to_path_buf());
            Ok(())
        };
        assert_eq!(
            register_in(&sources, &browser, &manifest_path, register).unwrap(),
            Registration::Registered
        );
        let copy = browser.join("host").join(host_binary());
        assert_eq!(std::fs::read(&copy).unwrap(), b"host v1");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&copy).unwrap().permissions().mode();
            assert_eq!(
                mode & 0o777,
                0o700,
                "the copy is executable for its owner only"
            );
        }
        let written: Value =
            serde_json::from_str(&std::fs::read_to_string(&manifest_path).unwrap()).unwrap();
        assert_eq!(written["path"], copy.to_string_lossy().as_ref());
        assert_eq!(*registered.borrow(), vec![manifest_path.clone()]);

        std::fs::write(&sources[0], b"host v2").unwrap();
        register_in(&sources, &browser, &manifest_path, register).unwrap();
        assert_eq!(std::fs::read(&copy).unwrap(), b"host v2");
        let names: Vec<_> = std::fs::read_dir(browser.join("host"))
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(names.len(), 1, "no staged or aside copy is left: {names:?}");
    }

    #[cfg(unix)]
    #[test]
    fn an_update_puts_a_new_file_in_place_and_leaves_the_running_one_intact() {
        use std::os::unix::fs::MetadataExt;
        let tmp = tempfile::tempdir().unwrap();
        let sources = bundled(&tmp.path().join("resources"), b"host v1");
        let browser = tmp.path().join("browser");
        let manifest_path = tmp.path().join("m/dev.speedwave.browser.json");
        register_in(&sources, &browser, &manifest_path, |_| Ok(())).unwrap();
        let copy = browser.join("host").join(host_binary());
        let running = std::fs::File::open(&copy).unwrap();
        let before = running.metadata().unwrap().ino();

        std::fs::write(&sources[0], b"host v2").unwrap();
        register_in(&sources, &browser, &manifest_path, |_| Ok(())).unwrap();

        assert_ne!(std::fs::metadata(&copy).unwrap().ino(), before);
        assert_eq!(std::fs::read(&copy).unwrap(), b"host v2");
        let mut old = Vec::new();
        std::io::Read::read_to_end(&mut &running, &mut old).unwrap();
        assert_eq!(old, b"host v1");
    }

    #[test]
    fn a_host_that_cannot_be_replaced_in_place_is_moved_aside_first() {
        let tmp = tempfile::tempdir().unwrap();
        let host = tmp.path().join(host_binary());
        std::fs::write(&host, b"running").unwrap();
        let source = tmp.path().join("source");
        std::fs::write(&source, b"new").unwrap();
        let attempts = RefCell::new(Vec::new());
        let in_use = |from: &Path, to: &Path| {
            attempts
                .borrow_mut()
                .push((from.to_path_buf(), to.to_path_buf()));
            if to == host && from != host && host.exists() {
                return Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied));
            }
            std::fs::rename(from, to)
        };

        install_host(&source, &host, &in_use).unwrap();

        assert_eq!(std::fs::read(&host).unwrap(), b"new");
        assert_eq!(attempts.borrow().len(), 3, "{:?}", attempts.borrow());
        let left: Vec<_> = std::fs::read_dir(tmp.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(left.len(), 2, "the host and the source only: {left:?}");
    }

    #[test]
    fn a_failed_replacement_restores_the_previous_host_and_drops_the_staged_copy() {
        let tmp = tempfile::tempdir().unwrap();
        let host = tmp.path().join(host_binary());
        std::fs::write(&host, b"running").unwrap();
        let source = tmp.path().join("source");
        std::fs::write(&source, b"new").unwrap();
        let refused = |from: &Path, to: &Path| {
            if to == host && std::fs::read(from).is_ok_and(|bytes| bytes == b"new") {
                return Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied));
            }
            std::fs::rename(from, to)
        };

        let err = install_host(&source, &host, &refused).unwrap_err();

        assert!(err.contains("replacing the host binary failed"), "{err}");
        assert_eq!(std::fs::read(&host).unwrap(), b"running");
        let left: Vec<_> = std::fs::read_dir(tmp.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(left.len(), 2, "the host and the source only: {left:?}");
    }

    #[test]
    fn a_missing_bundled_host_leaves_the_installed_copy_alone() {
        let tmp = tempfile::tempdir().unwrap();
        let (browser, manifest_path) = registered(tmp.path());
        let copy = browser.join("host").join(host_binary());
        let unreadable = tmp.path().join("resources-v2");
        std::fs::create_dir_all(unreadable.join(RESOURCE_SUBDIR).join(host_binary())).unwrap();
        let sources = vec![unreadable.join(RESOURCE_SUBDIR).join(host_binary())];
        assert_eq!(
            register_in(&sources, &browser, &manifest_path, |_| Ok(())).unwrap(),
            Registration::HostMissing,
            "a directory is not a host binary"
        );
        assert_eq!(std::fs::read(&copy).unwrap(), b"host");
    }

    #[test]
    fn a_registry_failure_is_reported() {
        let tmp = tempfile::tempdir().unwrap();
        let sources = bundled(&tmp.path().join("resources"), b"host");
        let err = register_in(
            &sources,
            &tmp.path().join("browser"),
            &tmp.path().join("m/dev.speedwave.browser.json"),
            |_| Err("registry refused".into()),
        )
        .unwrap_err();
        assert_eq!(err, "registry refused");
    }

    #[test]
    fn unregistration_removes_the_manifest_and_the_registry_entry_of_this_data_dir() {
        let tmp = tempfile::tempdir().unwrap();
        let (browser, manifest_path) = registered(tmp.path());
        let removed = RefCell::new(Vec::new());
        let unregister = |path: &Path| {
            removed.borrow_mut().push(path.to_path_buf());
            Ok(())
        };

        assert!(unregister_in(&browser, &manifest_path, unregister).unwrap());

        assert!(!manifest_path.exists());
        assert_eq!(*removed.borrow(), vec![manifest_path.clone()]);
        assert!(!unregister_in(&browser, &manifest_path, unregister).unwrap());
        assert_eq!(removed.borrow().len(), 1, "nothing left to unregister");
    }

    #[test]
    fn unregistration_leaves_the_registration_of_another_data_dir_alone() {
        let tmp = tempfile::tempdir().unwrap();
        let (_, manifest_path) = registered(tmp.path());
        let other = tmp.path().join("other/browser");

        let outcome = unregister_in(&other, &manifest_path, |_| {
            Err("the registry must not be touched".into())
        })
        .unwrap();

        assert!(!outcome);
        assert!(manifest_path.exists());
    }

    #[test]
    fn a_registry_failure_keeps_the_manifest_for_the_next_attempt() {
        let tmp = tempfile::tempdir().unwrap();
        let (browser, manifest_path) = registered(tmp.path());
        let err = unregister_in(&browser, &manifest_path, |_| Err("registry refused".into()))
            .unwrap_err();
        assert_eq!(err, "registry refused");
        assert!(manifest_path.exists());
    }
}

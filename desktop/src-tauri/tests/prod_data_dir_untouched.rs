//! Saving settings in a fresh process leaves the real data directory untouched.

#![expect(
    clippy::expect_used,
    reason = "test file uses expect() only, never unwrap()"
)]

use std::path::PathBuf;
use std::time::SystemTime;

use speedwave_runtime::api::{consts, settings};

fn regex_valid_data_dir() -> (tempfile::TempDir, PathBuf) {
    let outer = tempfile::tempdir().expect("tempdir");
    let child = outer.path().join("speedwave-desktop-prod-untouched");
    std::fs::create_dir(&child).expect("create child data dir");
    (outer, child)
}

fn snapshot(path: &std::path::Path) -> Option<SystemTime> {
    std::fs::metadata(path).ok().and_then(|m| m.modified().ok())
}

#[test]
#[serial_test::serial]
fn desktop_llm_save_smoke_does_not_touch_prod_data_dir() {
    let prod = dirs::home_dir().expect("home dir").join(consts::DATA_DIR);

    let before_exists = prod.exists();
    let before_mtime = snapshot(&prod);

    let (_outer, tmp_data_dir) = regex_valid_data_dir();

    std::env::set_var(consts::DATA_DIR_ENV, &tmp_data_dir);

    // SSOT-allow: deliberate bare call — the point of this test is proving it respects SPEEDWAVE_DATA_DIR in a fresh process.
    settings::update_machine(|machine| machine.set_keep_awake(false)).expect("update_machine");

    let saved_path = tmp_data_dir.join("settings.json");
    assert!(
        saved_path.is_file(),
        "smoke did not write settings.json at {saved_path:?}"
    );

    let after_exists = prod.exists();
    let after_mtime = snapshot(&prod);

    if !before_exists {
        assert!(
            !after_exists,
            "production data dir {prod:?} was CREATED by the smoke — isolation regressed"
        );
    } else {
        assert_eq!(
            before_mtime, after_mtime,
            "production data dir {prod:?} mtime CHANGED ({before_mtime:?} -> {after_mtime:?}) \
             — the smoke wrote into the real install"
        );
    }
}

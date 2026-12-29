//! Behavioural coverage for `update::maybe_prune_previous_bundle` via mocked
//! `LockedRuntime` call recording. Own binary: `consts::data_dir()` `OnceLock` resolves once.

#![expect(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test assertions on setup/mock calls that must not silently fail"
)]

use std::sync::OnceLock;

use speedwave_runtime::api::runtime::mock_runtime::MockRuntimeBuilder;
use speedwave_runtime::update_test_support::maybe_prune_previous_bundle;

/// The data dir basename is the instance name, which must be a lowercase slug, so the
/// random `tempdir()` name is not used as the data dir itself.
fn shared_data_dir() -> &'static std::path::Path {
    static DIR: OnceLock<(tempfile::TempDir, std::path::PathBuf)> = OnceLock::new();
    let (_guard, data_dir) = DIR.get_or_init(|| {
        let t = tempfile::tempdir().expect("tempdir");
        let data_dir = t.path().join("speedwave-test");
        std::fs::create_dir_all(&data_dir).expect("create data dir");
        std::env::set_var("SPEEDWAVE_DATA_DIR", &data_dir);
        (t, data_dir)
    });
    data_dir
}

fn legacy_state(applied: Option<&str>) -> speedwave_runtime::api::bundle::BundleState {
    speedwave_runtime::api::bundle::BundleState {
        applied_bundle_id: applied.map(str::to_string),
        ..Default::default()
    }
}

#[test]
#[serial_test::serial]
fn maybe_prune_previous_bundle_prunes_legacy_tags_on_migration() {
    let _ = shared_data_dir();
    let (rt, handles) = MockRuntimeBuilder::new().build();
    let manifest = speedwave_runtime::api::bundle::BundleManifest::for_tests("new-bundle");
    maybe_prune_previous_bundle(&rt, &legacy_state(Some("old-bundle")), &manifest);

    let removed = handles.remove_images_calls.lock().unwrap().clone();
    assert!(
        !removed.is_empty(),
        "remove_images must be called when migrating off a legacy bundle id"
    );
    assert!(
        removed[0].0.iter().any(|tag| tag.contains("old-bundle")),
        "removed tags must reference the old bundle ID, got: {:?}",
        removed[0].0
    );
}

#[test]
#[serial_test::serial]
fn maybe_prune_previous_bundle_skips_when_bundle_id_unchanged() {
    let _ = shared_data_dir();
    let (rt, handles) = MockRuntimeBuilder::new().build();
    let manifest = speedwave_runtime::api::bundle::BundleManifest::for_tests("same-bundle");
    maybe_prune_previous_bundle(&rt, &legacy_state(Some("same-bundle")), &manifest);

    assert!(
        handles.remove_images_calls.lock().unwrap().is_empty(),
        "remove_images must NOT be called when bundle ID is unchanged"
    );
}

#[test]
#[serial_test::serial]
fn maybe_prune_previous_bundle_skips_when_no_previous_bundle() {
    let _ = shared_data_dir();
    let (rt, handles) = MockRuntimeBuilder::new().build();
    let manifest = speedwave_runtime::api::bundle::BundleManifest::for_tests("new-bundle");
    maybe_prune_previous_bundle(&rt, &legacy_state(None), &manifest);

    assert!(
        handles.remove_images_calls.lock().unwrap().is_empty(),
        "remove_images must NOT be called on first install (no previous bundle)"
    );
}

#[test]
#[serial_test::serial]
fn maybe_prune_previous_bundle_prunes_replaced_per_image_tags() {
    let _ = shared_data_dir();
    let manifest = speedwave_runtime::api::bundle::BundleManifest::for_tests("newhash");
    let mut state = legacy_state(Some("aggregate-id"));
    state.applied_image_hashes = manifest.image_hashes.clone();
    state
        .applied_image_hashes
        .insert("speedwave-claude".to_string(), "oldhash".to_string());

    let (rt, handles) = MockRuntimeBuilder::new()
        .with_image_exists("speedwave-claude:oldhash", true)
        .build();
    maybe_prune_previous_bundle(&rt, &state, &manifest);

    let removed = handles.remove_images_calls.lock().unwrap().clone();
    assert_eq!(removed.len(), 1, "exactly one remove_images call expected");
    assert_eq!(removed[0].0, vec!["speedwave-claude:oldhash".to_string()]);
    assert!(
        !removed[0].0.iter().any(|tag| tag.contains("aggregate-id")),
        "non-empty per-image map must suppress the legacy single-id prune"
    );
}

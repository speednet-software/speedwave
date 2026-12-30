//! File-system primitives shared by Speedwave crates: owner-only permissions and atomic writes,
//! and the rules for names that become path segments.

mod handle;
mod names;
mod perms;
mod tree;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod xattr;

pub use handle::{link_count, opened_path};
pub use names::{is_valid_slug, validate_project_name, validate_slug};
#[cfg(any(test, feature = "test-support"))]
pub use perms::make_unreadable_for_test;
pub use perms::{
    atomic_write_temp_path, create_restricted_file, ensure_owner_only_dir, fsync_file_durable,
    fsync_parent_dir, is_atomic_write_temp_name, is_dead_atomic_write_temp,
    open_regular_file_no_follow, read_regular_file_no_follow, set_owner_only, set_owner_only_dir,
    sweep_stale_atomic_write_temp_files, with_file_lock_in, write_restricted_file,
    write_restricted_file_atomic, write_restricted_file_atomic_if_changed,
    write_shared_file_atomic, OWNER_EXECUTABLE_FILE_MODE, OWNER_ONLY_DIR_MODE,
    OWNER_ONLY_FILE_MODE,
};
pub use tree::{check_tree, ensure_tree, TreePolicy, TreeReport, TreeViolation, ViolationKind};
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub use xattr::remove_extended_attribute;

//! File-system primitives shared by Speedwave crates: owner-only permissions and atomic writes,
//! and the rules for names that become path segments.

pub mod names;
pub mod perms;
pub mod tree;

//! Owner and mode repair and check of one directory tree.

use std::path::{Path, PathBuf};

/// Modes the tree must have and the uid that owns it.
pub struct TreePolicy {
    /// Mode of every directory.
    pub dir_mode: u32,
    /// Mode of every regular file.
    pub file_mode: u32,
    /// Uid that owns the entries; entries of another uid are not repaired.
    pub owner_uid: u32,
}

/// Outcome of [`ensure_tree`].
#[derive(Debug, Default, PartialEq, Eq)]
pub struct TreeReport {
    /// Entries whose mode was changed.
    pub fixed: Vec<PathBuf>,
    /// Entries that are wrong and cannot be repaired by the owner.
    pub unfixable: Vec<PathBuf>,
}

/// One entry that does not match the policy.
#[derive(Debug, PartialEq, Eq)]
pub struct TreeViolation {
    /// Location of the entry.
    pub path: PathBuf,
    /// Whether the entry is a directory.
    pub is_dir: bool,
    /// What differs from the policy.
    pub kind: ViolationKind,
}

/// How an entry differs from the policy.
#[derive(Debug, PartialEq, Eq)]
pub enum ViolationKind {
    /// The permission bits differ.
    WrongMode {
        /// Mode of the entry.
        actual: u32,
        /// Mode the policy asks for.
        expected: u32,
    },
    /// The entry belongs to another uid.
    WrongOwner {
        /// Uid of the entry.
        actual: u32,
        /// Uid the policy asks for.
        expected: u32,
    },
}

/// Sets the policy modes on `root` and everything below it, never following symlinks.
///
/// `root` is a directory or a regular file; a missing `root` gives an empty report.
pub fn ensure_tree(root: &Path, policy: &TreePolicy) -> anyhow::Result<TreeReport> {
    walk::repair(root, policy)
}

/// Lists the entries of `root` and everything below it that differ from the policy.
pub fn check_tree(root: &Path, policy: &TreePolicy) -> Vec<TreeViolation> {
    walk::inspect(root, policy)
}

#[cfg(unix)]
mod walk {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    use std::path::Path;

    use anyhow::Context;
    use rustix::fd::{AsFd, BorrowedFd, OwnedFd};
    use rustix::fs::{
        fchmod, fstat, openat, statat, AtFlags, Dir, FileType, Mode, OFlags, RawMode, Stat, CWD,
    };
    use rustix::io::Errno;
    use rustix::path::Arg;

    use super::{TreePolicy, TreeReport, TreeViolation, ViolationKind};

    enum Pass<'a> {
        Repair(&'a mut TreeReport),
        Check(&'a mut Vec<TreeViolation>),
    }

    struct Walk<'a> {
        policy: &'a TreePolicy,
        pass: Pass<'a>,
        before_open: &'a mut dyn FnMut(&Path),
    }

    struct Entry<'a> {
        path: &'a Path,
        mode: u32,
        uid: u32,
        is_dir: bool,
    }

    pub(super) fn repair(root: &Path, policy: &TreePolicy) -> anyhow::Result<TreeReport> {
        let mut report = TreeReport::default();
        repair_with(root, policy, &mut report, &mut |_| {})?;
        Ok(report)
    }

    pub(super) fn inspect(root: &Path, policy: &TreePolicy) -> Vec<TreeViolation> {
        let mut violations = Vec::new();
        let mut walk = Walk {
            policy,
            pass: Pass::Check(&mut violations),
            before_open: &mut |_| {},
        };
        if let Err(e) = visit(CWD, root, root, &mut walk) {
            log::warn!("tree check: {e:#}");
        }
        violations
    }

    fn repair_with(
        root: &Path,
        policy: &TreePolicy,
        report: &mut TreeReport,
        before_open: &mut dyn FnMut(&Path),
    ) -> anyhow::Result<()> {
        let mut walk = Walk {
            policy,
            pass: Pass::Repair(report),
            before_open,
        };
        visit(CWD, root, root, &mut walk)
    }

    fn visit<P: Arg + Copy>(
        parent: BorrowedFd<'_>,
        name: P,
        path: &Path,
        walk: &mut Walk<'_>,
    ) -> anyhow::Result<()> {
        let stat = match statat(parent, name, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(stat) => stat,
            Err(Errno::NOENT) => return Ok(()),
            Err(e) => {
                log::warn!("tree walk: cannot read {}: {e}", path.display());
                return Ok(());
            }
        };
        let Some(entry) = entry_of(path, &stat) else {
            return Ok(());
        };
        let repairing = matches!(walk.pass, Pass::Repair(_));
        match &mut walk.pass {
            Pass::Check(violations) => violations.extend(violations_of(&entry, walk.policy)),
            Pass::Repair(report) if entry.uid != walk.policy.owner_uid => {
                report.unfixable.push(path.to_path_buf());
            }
            Pass::Repair(_) => {}
        }
        (walk.before_open)(path);

        let fix = repairing && needs_fix(&entry, walk.policy);
        if !entry.is_dir && !fix {
            return Ok(());
        }
        let flags = if entry.is_dir {
            OFlags::DIRECTORY
        } else {
            OFlags::NONBLOCK
        };
        let opened = match openat(
            parent,
            name,
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | flags,
            Mode::empty(),
        ) {
            Ok(fd) => fd,
            Err(Errno::NOENT | Errno::LOOP | Errno::NOTDIR) => return Ok(()),
            Err(e) => {
                log::warn!("tree walk: cannot open {}: {e}", path.display());
                if let (true, Pass::Repair(report)) = (fix, &mut walk.pass) {
                    report.unfixable.push(path.to_path_buf());
                }
                return Ok(());
            }
        };
        let Ok(stat) = fstat(&opened) else {
            return Ok(());
        };
        let Some(current) = entry_of(path, &stat).filter(|now| now.is_dir == entry.is_dir) else {
            return Ok(());
        };
        if let Pass::Repair(report) = &mut walk.pass {
            if needs_fix(&current, walk.policy) {
                chmod_open(
                    &opened,
                    &current,
                    wanted_mode(&current, walk.policy),
                    report,
                )?;
            }
        }
        if current.is_dir {
            visit_children(&opened, path, walk)?;
        }
        Ok(())
    }

    fn visit_children(dir: &OwnedFd, path: &Path, walk: &mut Walk<'_>) -> anyhow::Result<()> {
        for name in entry_names(dir, path) {
            let child = path.join(std::ffi::OsStr::from_bytes(name.to_bytes()));
            visit(dir.as_fd(), &name, &child, walk)?;
        }
        Ok(())
    }

    fn entry_of<'a>(path: &'a Path, stat: &Stat) -> Option<Entry<'a>> {
        let is_dir = match FileType::from_raw_mode(stat.st_mode as RawMode) {
            FileType::Directory => true,
            FileType::RegularFile => false,
            _ => return None,
        };
        Some(Entry {
            path,
            mode: (u64::from(stat.st_mode) & 0o777) as u32,
            uid: stat.st_uid,
            is_dir,
        })
    }

    fn entry_names(dir: &OwnedFd, path: &Path) -> Vec<CString> {
        let entries = match Dir::read_from(dir) {
            Ok(entries) => entries,
            Err(e) => {
                log::warn!("tree walk: cannot read {}: {e}", path.display());
                return Vec::new();
            }
        };
        let mut names = Vec::new();
        for entry in entries {
            match entry {
                Ok(entry) => names.push(entry.file_name().to_owned()),
                Err(e) => {
                    log::warn!("tree walk: cannot read {}: {e}", path.display());
                    break;
                }
            }
        }
        names.retain(|name| !matches!(name.to_bytes(), b"." | b".."));
        names
    }

    fn wanted_mode(entry: &Entry<'_>, policy: &TreePolicy) -> u32 {
        if entry.is_dir {
            policy.dir_mode
        } else {
            policy.file_mode
        }
    }

    fn needs_fix(entry: &Entry<'_>, policy: &TreePolicy) -> bool {
        entry.uid == policy.owner_uid && entry.mode != wanted_mode(entry, policy)
    }

    fn violations_of(entry: &Entry<'_>, policy: &TreePolicy) -> Vec<TreeViolation> {
        let mut violations = Vec::new();
        if entry.uid != policy.owner_uid {
            violations.push(TreeViolation {
                path: entry.path.to_path_buf(),
                is_dir: entry.is_dir,
                kind: ViolationKind::WrongOwner {
                    actual: entry.uid,
                    expected: policy.owner_uid,
                },
            });
        }
        let expected = wanted_mode(entry, policy);
        if entry.mode != expected {
            violations.push(TreeViolation {
                path: entry.path.to_path_buf(),
                is_dir: entry.is_dir,
                kind: ViolationKind::WrongMode {
                    actual: entry.mode,
                    expected,
                },
            });
        }
        violations
    }

    fn chmod_open(
        fd: &OwnedFd,
        entry: &Entry<'_>,
        target: u32,
        report: &mut TreeReport,
    ) -> anyhow::Result<()> {
        fchmod(fd, Mode::from_raw_mode(target as RawMode))
            .map_err(std::io::Error::from)
            .with_context(|| format!("failed to fix permissions on {}", entry.path.display()))?;
        log::warn!(
            "fixed permissions on {}: {:#05o} -> {target:#05o}",
            entry.path.display(),
            entry.mode
        );
        report.fixed.push(entry.path.to_path_buf());
        Ok(())
    }

    #[cfg(test)]
    #[expect(
        clippy::unwrap_used,
        reason = "test-only module: unwraps assert setup succeeded"
    )]
    mod tests {
        use super::*;
        use crate::tree::{check_tree, ensure_tree};
        use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
        use std::path::PathBuf;

        fn policy_for(path: &Path) -> TreePolicy {
            TreePolicy {
                dir_mode: 0o700,
                file_mode: 0o600,
                owner_uid: std::fs::metadata(path).unwrap().uid(),
            }
        }

        fn set_mode(path: &Path, mode: u32) {
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
        }

        fn get_mode(path: &Path) -> u32 {
            std::fs::metadata(path).unwrap().permissions().mode() & 0o777
        }

        fn write_file(path: &Path, mode: u32) {
            std::fs::write(path, "x").unwrap();
            set_mode(path, mode);
        }

        fn make_dir(path: &Path, mode: u32) {
            std::fs::create_dir_all(path).unwrap();
            set_mode(path, mode);
        }

        fn is_root(tmp: &Path) -> bool {
            std::fs::metadata(tmp).unwrap().uid() == 0
        }

        #[test]
        fn ensure_sets_the_policy_modes_on_the_root_and_everything_below() {
            let tmp = tempfile::tempdir().unwrap();
            let root = tmp.path().join("root");
            make_dir(&root.join("a/b"), 0o755);
            set_mode(&root.join("a"), 0o755);
            set_mode(&root, 0o755);
            write_file(&root.join("top.txt"), 0o644);
            write_file(&root.join("a/b/leaf.txt"), 0o664);
            let policy = policy_for(&root);

            let report = ensure_tree(&root, &policy).unwrap();

            for dir in ["", "a", "a/b"] {
                assert_eq!(get_mode(&root.join(dir)), 0o700, "{dir}");
            }
            for file in ["top.txt", "a/b/leaf.txt"] {
                assert_eq!(get_mode(&root.join(file)), 0o600, "{file}");
            }
            let mut fixed = report.fixed.clone();
            fixed.sort();
            let mut expected: Vec<PathBuf> = ["", "a", "a/b", "top.txt", "a/b/leaf.txt"]
                .iter()
                .map(|p| root.join(p))
                .collect();
            expected.sort();
            assert_eq!(fixed, expected);
            assert!(report.unfixable.is_empty());
        }

        #[test]
        fn ensure_uses_the_modes_of_the_policy() {
            let tmp = tempfile::tempdir().unwrap();
            let root = tmp.path().join("root");
            make_dir(&root, 0o700);
            write_file(&root.join("f"), 0o600);
            let policy = TreePolicy {
                dir_mode: 0o750,
                file_mode: 0o640,
                owner_uid: std::fs::metadata(&root).unwrap().uid(),
            };

            ensure_tree(&root, &policy).unwrap();

            assert_eq!(get_mode(&root), 0o750);
            assert_eq!(get_mode(&root.join("f")), 0o640);
            assert!(check_tree(&root, &policy).is_empty());
        }

        #[test]
        fn ensure_changes_a_file_that_has_only_owner_bits() {
            let tmp = tempfile::tempdir().unwrap();
            let file = tmp.path().join("f");
            write_file(&file, 0o700);

            let report = ensure_tree(&file, &policy_for(tmp.path())).unwrap();

            assert_eq!(get_mode(&file), 0o600);
            assert_eq!(report.fixed, vec![file]);
        }

        #[test]
        fn ensure_accepts_a_single_regular_file_as_root() {
            let tmp = tempfile::tempdir().unwrap();
            let file = tmp.path().join("state.json");
            let sibling = tmp.path().join("sibling.json");
            write_file(&file, 0o644);
            write_file(&sibling, 0o644);

            let report = ensure_tree(&file, &policy_for(tmp.path())).unwrap();

            assert_eq!(get_mode(&file), 0o600);
            assert_eq!(get_mode(&sibling), 0o644);
            assert_eq!(report.fixed, vec![file]);
        }

        #[test]
        fn a_missing_root_gives_an_empty_result() {
            let tmp = tempfile::tempdir().unwrap();
            let absent = tmp.path().join("absent");
            let policy = policy_for(tmp.path());

            assert_eq!(
                ensure_tree(&absent, &policy).unwrap(),
                TreeReport::default()
            );
            assert!(check_tree(&absent, &policy).is_empty());
        }

        #[test]
        fn a_tree_that_matches_the_policy_is_left_alone() {
            let tmp = tempfile::tempdir().unwrap();
            let root = tmp.path().join("root");
            make_dir(&root.join("sub"), 0o700);
            set_mode(&root, 0o700);
            write_file(&root.join("sub/f"), 0o600);
            let policy = policy_for(&root);

            let report = ensure_tree(&root, &policy).unwrap();

            assert_eq!(report, TreeReport::default());
            assert!(check_tree(&root, &policy).is_empty());
        }

        #[test]
        fn ensure_fixes_a_deep_tree() {
            let tmp = tempfile::tempdir().unwrap();
            let root = tmp.path().join("root");
            let deep = root.join("a/b/c/d/e");
            make_dir(&deep, 0o755);
            for dir in ["a", "a/b", "a/b/c", "a/b/c/d"] {
                set_mode(&root.join(dir), 0o755);
            }
            write_file(&deep.join("leaf.txt"), 0o664);
            let policy = policy_for(&root);

            ensure_tree(&root, &policy).unwrap();

            assert_eq!(get_mode(&deep), 0o700);
            assert_eq!(get_mode(&deep.join("leaf.txt")), 0o600);
            assert!(check_tree(&root, &policy).is_empty());
        }

        #[test]
        fn ensure_does_not_repair_entries_of_another_uid() {
            let tmp = tempfile::tempdir().unwrap();
            let root = tmp.path().join("root");
            make_dir(&root, 0o755);
            write_file(&root.join("f"), 0o644);
            let mut policy = policy_for(&root);
            policy.owner_uid += 1;

            let report = ensure_tree(&root, &policy).unwrap();

            assert!(report.fixed.is_empty());
            let mut unfixable = report.unfixable.clone();
            unfixable.sort();
            assert_eq!(unfixable, vec![root.clone(), root.join("f")]);
            assert_eq!(get_mode(&root), 0o755);
            assert_eq!(get_mode(&root.join("f")), 0o644);
        }

        #[test]
        fn ensure_reports_a_directory_it_cannot_open() {
            let tmp = tempfile::tempdir().unwrap();
            if is_root(tmp.path()) {
                return;
            }
            let root = tmp.path().join("root");
            let closed = root.join("closed");
            make_dir(&closed, 0o000);
            set_mode(&root, 0o700);
            let policy = policy_for(&root);

            let report = ensure_tree(&root, &policy).unwrap();
            set_mode(&closed, 0o700);

            assert_eq!(report.unfixable, vec![closed]);
        }

        #[test]
        fn check_reports_modes_and_owners_without_changing_anything() {
            let tmp = tempfile::tempdir().unwrap();
            let root = tmp.path().join("root");
            make_dir(&root.join("sub"), 0o755);
            set_mode(&root, 0o700);
            write_file(&root.join("sub/f"), 0o644);
            let mut policy = policy_for(&root);

            let mut violations = check_tree(&root, &policy);
            violations.sort_by(|a, b| a.path.cmp(&b.path));
            let uid = policy.owner_uid;

            assert_eq!(
                violations,
                vec![
                    TreeViolation {
                        path: root.join("sub"),
                        is_dir: true,
                        kind: ViolationKind::WrongMode {
                            actual: 0o755,
                            expected: 0o700
                        },
                    },
                    TreeViolation {
                        path: root.join("sub/f"),
                        is_dir: false,
                        kind: ViolationKind::WrongMode {
                            actual: 0o644,
                            expected: 0o600
                        },
                    },
                ]
            );
            assert_eq!(get_mode(&root.join("sub")), 0o755);
            assert_eq!(get_mode(&root.join("sub/f")), 0o644);

            policy.owner_uid = uid + 1;
            let owners = check_tree(&root.join("sub/f"), &policy);
            assert!(owners.contains(&TreeViolation {
                path: root.join("sub/f"),
                is_dir: false,
                kind: ViolationKind::WrongOwner {
                    actual: uid,
                    expected: uid + 1
                },
            }));
        }

        #[test]
        fn check_reports_a_directory_it_cannot_open_by_its_mode() {
            let tmp = tempfile::tempdir().unwrap();
            if is_root(tmp.path()) {
                return;
            }
            let root = tmp.path().join("root");
            let closed = root.join("closed");
            make_dir(&closed, 0o000);
            set_mode(&root, 0o700);

            let violations = check_tree(&root, &policy_for(&root));
            set_mode(&closed, 0o700);

            assert_eq!(violations.len(), 1, "{violations:?}");
            assert_eq!(
                violations[0].kind,
                ViolationKind::WrongMode {
                    actual: 0,
                    expected: 0o700
                }
            );
        }

        #[test]
        fn symlinks_are_skipped_and_not_followed() {
            let tmp = tempfile::tempdir().unwrap();
            let root = tmp.path().join("root");
            let outside = tmp.path().join("outside");
            make_dir(&root, 0o700);
            make_dir(&outside.join("sub"), 0o755);
            set_mode(&outside, 0o755);
            let outside_file = outside.join("inner.txt");
            write_file(&outside_file, 0o644);
            let loose = tmp.path().join("loose.txt");
            write_file(&loose, 0o644);
            std::os::unix::fs::symlink(&outside, root.join("linked")).unwrap();
            std::os::unix::fs::symlink(&loose, root.join("link.txt")).unwrap();
            let policy = policy_for(&root);

            let report = ensure_tree(&root, &policy).unwrap();

            assert_eq!(report, TreeReport::default());
            assert!(check_tree(&root, &policy).is_empty());
            assert_eq!(get_mode(&outside), 0o755);
            assert_eq!(get_mode(&outside.join("sub")), 0o755);
            assert_eq!(get_mode(&outside_file), 0o644);
            assert_eq!(get_mode(&loose), 0o644);
        }

        #[test]
        fn a_symlink_as_root_is_skipped() {
            let tmp = tempfile::tempdir().unwrap();
            let outside = tmp.path().join("outside");
            make_dir(&outside, 0o755);
            write_file(&outside.join("inner.txt"), 0o644);
            let link = tmp.path().join("link");
            std::os::unix::fs::symlink(&outside, &link).unwrap();
            let policy = policy_for(tmp.path());

            assert_eq!(ensure_tree(&link, &policy).unwrap(), TreeReport::default());
            assert!(check_tree(&link, &policy).is_empty());
            assert_eq!(get_mode(&outside), 0o755);
            assert_eq!(get_mode(&outside.join("inner.txt")), 0o644);
        }

        #[test]
        fn a_directory_swapped_for_a_symlink_is_not_followed() {
            let tmp = tempfile::tempdir().unwrap();
            let root = tmp.path().join("root");
            let outside = tmp.path().join("outside");
            make_dir(&root.join("victim"), 0o755);
            make_dir(&outside.join("sub"), 0o755);
            set_mode(&outside, 0o755);
            let outside_file = outside.join("inner.txt");
            write_file(&outside_file, 0o644);
            let policy = policy_for(&root);
            let mut report = TreeReport::default();

            repair_with(&root, &policy, &mut report, &mut |path| {
                if path.ends_with("victim") {
                    std::fs::remove_dir(path).unwrap();
                    std::os::unix::fs::symlink(&outside, path).unwrap();
                }
            })
            .unwrap();

            assert!(!report.fixed.contains(&root.join("victim")));
            assert_eq!(get_mode(&outside), 0o755);
            assert_eq!(get_mode(&outside.join("sub")), 0o755);
            assert_eq!(get_mode(&outside_file), 0o644);
        }

        #[test]
        fn an_entry_removed_before_the_fix_is_skipped() {
            let tmp = tempfile::tempdir().unwrap();
            let root = tmp.path().join("root");
            make_dir(&root.join("gone-dir/inner"), 0o755);
            write_file(&root.join("gone-file"), 0o644);
            write_file(&root.join("kept"), 0o644);
            let policy = policy_for(&root);
            let mut report = TreeReport::default();

            repair_with(&root, &policy, &mut report, &mut |path| {
                if path.ends_with("gone-dir") {
                    std::fs::remove_dir_all(path).unwrap();
                } else if path.ends_with("gone-file") {
                    std::fs::remove_file(path).unwrap();
                }
            })
            .unwrap();

            assert_eq!(get_mode(&root.join("kept")), 0o600);
            assert!(report.fixed.contains(&root.join("kept")));
            assert!(!report.fixed.contains(&root.join("gone-file")));
            assert!(!report.fixed.contains(&root.join("gone-dir")));
        }

        #[test]
        fn the_mode_is_taken_from_the_opened_file() {
            let tmp = tempfile::tempdir().unwrap();
            let root = tmp.path().join("root");
            make_dir(&root, 0o700);
            let swapped = root.join("swapped");
            write_file(&swapped, 0o644);
            let policy = policy_for(&root);
            let mut report = TreeReport::default();

            repair_with(&root, &policy, &mut report, &mut |path| {
                if path.ends_with("swapped") {
                    std::fs::remove_file(path).unwrap();
                    write_file(path, 0o600);
                }
            })
            .unwrap();

            assert_eq!(get_mode(&swapped), 0o600);
            assert!(report.fixed.is_empty(), "{report:?}");
        }

        #[test]
        fn a_file_swapped_for_a_directory_is_left_alone() {
            let tmp = tempfile::tempdir().unwrap();
            let root = tmp.path().join("root");
            make_dir(&root, 0o700);
            let swapped = root.join("swapped");
            write_file(&swapped, 0o644);
            let policy = policy_for(&root);
            let mut report = TreeReport::default();

            repair_with(&root, &policy, &mut report, &mut |path| {
                if path.ends_with("swapped") {
                    std::fs::remove_file(path).unwrap();
                    make_dir(path, 0o755);
                }
            })
            .unwrap();

            assert_eq!(get_mode(&swapped), 0o755);
            assert!(report.fixed.is_empty(), "{report:?}");
        }
    }
}

#[cfg(not(unix))]
mod walk {
    use std::path::Path;

    use super::{TreePolicy, TreeReport, TreeViolation};

    pub(super) fn repair(_root: &Path, _policy: &TreePolicy) -> anyhow::Result<TreeReport> {
        log::debug!("tree permission repair skipped (non-Unix)");
        Ok(TreeReport::default())
    }

    pub(super) fn inspect(_root: &Path, _policy: &TreePolicy) -> Vec<TreeViolation> {
        Vec::new()
    }
}

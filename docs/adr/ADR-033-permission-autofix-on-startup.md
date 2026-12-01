# ADR-033: Permission Auto-Fix on Startup

## Status

Accepted

## Context

Commit `84e6dbb` introduced `SecurityCheck::check_file_security()` which validates that security-sensitive files and directories under `~/.speedwave/` have correct Unix permissions (`0o700` for directories, `0o600` for files). However, the code that creates these paths uses `std::fs::create_dir_all()` which applies umask defaults (typically `0o755` for directories) and `std::fs::write()` which creates files with `0o644`[^1]. This means every existing user would be blocked from starting containers after upgrading.

The affected paths include token directories (`tokens/<project>/<service>/`), the top-level `secrets/`, `snapshots/`, `tokens/` directories, `ide-bridge/`, and `bundle-state.json`.

Three approaches were considered:

1. **Reject and require manual fix** — Show error messages with `chmod` remediation instructions. Blocked every existing user on upgrade with no automatic recovery.
2. **Auto-fix before SecurityCheck** — Transparently correct mode bits at startup, then run SecurityCheck as defense-in-depth.
3. **Remove SecurityCheck for mode bits** — Rely only on creation-time fixes. Would not fix existing installations.

## Decision

We implement approach 2 (auto-fix) combined with creation-time fixes:

### Auto-fix (`ensure_data_dir_permissions`)

A new `fs_security` module in `speedwave-runtime` provides `ensure_data_dir_permissions()` which is called before `SecurityCheck::run()` on all container start paths (CLI, Desktop, update, rollback). It:

- Walks the `data_dir` tree recursively with `walk_data_dir()`, the one enumeration `SecurityCheck::check_file_security()` also uses (single source of truth); no directory list or knowledge of what lives where is hard-coded
- For each directory and regular file: a directory must be `0o700`; a file loses its group and other bits (`mode & 0o077` must be 0) and keeps its owner bits, so executables under `bin/` or `nodejs/` keep their exec bit. A differing mode is fixed with `fchmod` on the opened descriptor
- Logs each fix at `warn!` level (degraded condition that was auto-remediated)
- Skips symlinks and does not descend into them (same safety logic as SecurityCheck); an unreadable directory is logged and skipped
- Does not repair a path owned by another UID, which SecurityCheck reports
- Propagates errors: if `fchmod` fails, startup fails with a clear error

### Diagnostic-only for `speedwave check`

The `speedwave check` subcommand does NOT call autofix. It reports violations for diagnostic purposes, giving users visibility into permission state without modifying it.

### Ownership (UID) not auto-fixed

Auto-fix corrects only mode bits (chmod). Ownership mismatches (UID) are not auto-fixed because `chown` requires root privileges[^2]. SecurityCheck reports UID mismatches with remediation instructions (`chown $(id -u)`).

### Security risk analysis

Auto-applying `chmod` (`0o700` on directories, removal of group and other bits on files) without explicit user consent is safe because:

- It only **tightens** permissions (never loosens) — the target modes are strictly more restrictive than umask defaults
- The affected paths are exclusively within `~/.speedwave/`, a directory owned by the current user
- The operation is idempotent — re-running on already-correct paths is a no-op
- The walk is fd-relative (`crates/speedwave-runtime/src/fs_security.rs`, `walk_data_dir`): each directory is opened from its parent's descriptor with `O_NOFOLLOW | O_DIRECTORY`, children are stat'ed with `fstatat(AT_SYMLINK_NOFOLLOW)`, and a mode is changed with `fchmod` on a descriptor opened the same way, never by absolute path. A directory replaced by a symlink while the walk runs is therefore not followed[^3]. A directory that cannot be opened (permission denied, symlink, vanished) is skipped, so one that is not readable by its owner is reported by SecurityCheck but not repaired; a file its owner cannot open for reading is skipped the same way and still reported by the check
- Errors are propagated, not swallowed — a failed `chmod` blocks startup with an actionable message

## Consequences

### Positive

- Existing users upgrade seamlessly — no manual permission fixes required
- SecurityCheck remains as defense-in-depth (catches issues autofix cannot handle, e.g., UID mismatches)
- `walk_data_dir()` eliminates path enumeration duplication between autofix and SecurityCheck
- Creation-time fixes prevent the problem from recurring on new installations

### Negative

- Auto-modifying filesystem state without user consent may surprise security-conscious users (mitigated by `warn!` logging)
- The autofix reads every entry under `~/.speedwave/`, so its cost is proportional to the number of entries there; it has not been measured

[^1]: https://man7.org/linux/man-pages/man2/mkdir.2.html - `create_dir_all` calls the Unix `mkdir` syscall on each path component (https://doc.rust-lang.org/std/fs/fn.create_dir_all.html), whose resulting directory mode is `(mode & ~umask & 0777)`

[^2]: https://man7.org/linux/man-pages/man2/chown.2.html - `chown` requires `CAP_CHOWN` capability (root) to change file ownership

[^3]: https://man7.org/linux/man-pages/man2/openat.2.html - `O_NOFOLLOW` makes `openat` fail instead of following a symbolic link in the final path component

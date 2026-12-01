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

- Applies one policy (directories `0o700`, regular files `0o600`, owner = the uid of the data dir) with `speedwave_fs::tree::ensure_tree` to each of Speedwave's own roots: `snapshots`, `tokens`, `oauth`, `ide-bridge`, `claude-managed`, `bundle-state.json` and `mcp-os.lock.json`, and to the secrets tree and the key file through `speedwave_secret_store::ensure_store_permissions`. `fs_security::protected_roots` is the one list of roots; `SecurityCheck::check_file_security()` reads it and calls `check_tree` and `check_store_permissions` over the same roots with the same policy
- Does not walk any other directory. `claude-home`, `claude-resources`, `lima`, `logs`, `audit` and `usage` are written by containers or by Lima, at any time, with their own modes; a walk over them fixed files between the autofix and the check and made the check fail on the next write (e2e probe, 32 violations under `claude-home/.../plugins/marketplaces`)
- A differing mode is fixed with `fchmod` on the opened descriptor and logged at `warn!` level (degraded condition that was auto-remediated)
- Skips symlinks and does not descend into them (same safety logic as SecurityCheck); an entry the owner cannot open is changed without opening it, see below
- Does not repair a path owned by another UID, which SecurityCheck reports
- Propagates errors: if `fchmod` fails, startup fails with a clear error

### Diagnostic-only for `speedwave check`

The `speedwave check` subcommand does NOT call autofix. It reports violations for diagnostic purposes, giving users visibility into permission state without modifying it.

### Ownership (UID) not auto-fixed

Auto-fix corrects only mode bits (chmod). Ownership mismatches (UID) are not auto-fixed because `chown` requires root privileges[^2]. SecurityCheck reports UID mismatches with remediation instructions (`chown $(id -u)`).

### Security risk analysis

Auto-applying `chmod` (`0o700` on directories, `0o600` on files) without explicit user consent is safe because:

- It removes group and other access: the target modes `0o700` and `0o600` grant group and other nothing, which is stricter than umask defaults. It can widen the owner's own access, for example `0o400` becomes `0o600`
- The affected paths are exclusively within `~/.speedwave/`, a directory owned by the current user
- The operation is idempotent — re-running on already-correct paths is a no-op
- The walk is fd-relative (`crates/speedwave-fs/src/tree.rs`): each directory is opened from its parent's descriptor with `O_NOFOLLOW | O_DIRECTORY`, children are stat'ed with `fstatat(AT_SYMLINK_NOFOLLOW)`, and a mode is changed with `fchmod` on a descriptor opened the same way, never by absolute path. A directory replaced by a symlink while the walk runs is therefore not followed[^3]. A directory or file that vanished or became a symlink is skipped. An entry of the data dir's owner that the owner cannot open (a directory at `0o300`, a file at `0o000`) is changed with `fchmodat` and `AT_SYMLINK_NOFOLLOW` relative to its parent's descriptor[^4], and a directory is then opened to descend. Where that call is not supported (rustix 1.1.6 returns `EOPNOTSUPP` for the flag on Linux, `crates/speedwave-fs/src/tree.rs` reports the entry as not repairable; Speedwave runs on macOS and Windows only), SecurityCheck still reports it
- Errors are propagated, not swallowed — a failed `chmod` blocks startup with an actionable message

## Consequences

### Positive

- Existing users upgrade seamlessly — no manual permission fixes required
- SecurityCheck remains as defense-in-depth (catches issues autofix cannot handle, e.g., UID mismatches)
- `protected_roots()` and the shared tree policy remove the duplication between autofix and SecurityCheck
- Creation-time fixes prevent the problem from recurring on new installations

### Negative

- Auto-modifying filesystem state without user consent may surprise security-conscious users (mitigated by `warn!` logging)
- The autofix reads every entry under the protected roots, so its cost is proportional to the number of entries there; it has not been measured
- A new Speedwave-owned directory with secrets needs an entry in `protected_roots`; one that is written by a container must not get one

[^1]: https://man7.org/linux/man-pages/man2/mkdir.2.html - `create_dir_all` calls the Unix `mkdir` syscall on each path component (https://doc.rust-lang.org/std/fs/fn.create_dir_all.html), whose resulting directory mode is `(mode & ~umask & 0777)`

[^2]: https://man7.org/linux/man-pages/man2/chown.2.html - `chown` requires `CAP_CHOWN` capability (root) to change file ownership

[^3]: https://man7.org/linux/man-pages/man2/openat.2.html - `O_NOFOLLOW` makes `openat` fail instead of following a symbolic link in the final path component

[^4]: https://man7.org/linux/man-pages/man2/chmod.2.html - `fchmodat` with `AT_SYMLINK_NOFOLLOW` changes a symbolic link itself instead of its target (support is platform dependent)

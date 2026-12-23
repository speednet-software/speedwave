# ADR-117: Secret store and file primitives in their own crates

> **Status:** Accepted
> **Date:** 2026-11-29
> **Context:** SPEED-1062. [ADR-116](ADR-116-secret-store.md) put the secret store in a module of `speedwave-runtime`. This ADR moves it, and the file primitives it uses, into their own crates. Behaviour does not change.

## Context

[ADR-116](ADR-116-secret-store.md) item 1 says that only the secret store knows where a secret lives on disk and what the file is called. While the store was a module of `crates/speedwave-runtime`, every runtime module could see its `pub(crate)` items, so the rule held because review enforced it. `crates/speedwave-migrations` used the store through `speedwave-runtime`, which tied the migrations to the whole runtime for one module. SPEED-1012 adds a second `KeySource` (the macOS keychain and the Windows credential store) with system dependencies; the store crate is the place for them, not the runtime.

The file primitives the store needs (owner-only permissions, atomic and durable writes, the file lock) lived in `crates/speedwave-runtime/src/fs_perms.rs`, and the project name and slug rules lived in `validation.rs` and `plugin`. The hex encoder existed twice: `bytes_to_hex` in runtime `bundle.rs` and `hex::encode` in `crates/speedwave-crypto/src/hex.rs`.

## Decision

1. **The store is a crate.** `crates/speedwave-secret-store` (package `speedwave-secret-store`) holds `SecretStore`, `SecretName`, `SecretStoreError`, `secret_store_state`, the recovery functions and the key source. The compiler now enforces ADR-116 item 1 for everything that is not public: the `.enc` suffix, the layout and the file name builder (`SecretName::file_name`) are private to the store crate. The store exposes no path. Callers use `exists` and `secret_exists_in` (presence), `sealed_bytes` (the sealed file contents, to detect a changed secret without decrypting), `with_lock` (run a closure under the per-secret lock) and `remove_project_secrets` (project removal). `SecretStore::file_path`, `lock_path` and `KEY_FILE` are not public (SPEED-1076). The store repairs and checks its own permissions through `ensure_store_permissions` and `check_store_permissions`, which take the data dir and a `speedwave_fs::TreePolicy` and return `PermissionReport` and `PermissionViolation`: the location is display text for a user report, never a `PathBuf`.
2. **The boundary.** What moved is every file of the former `crates/speedwave-runtime/src/secret_store/` except `fields.rs`. `crates/speedwave-runtime/src/secret_store/` keeps `mod.rs` and `fields.rs` (`builtin_secret_fields`, `is_builtin_secret_field`): the adapter from the `consts` service catalog to the store. The catalog stays in runtime, so the store crate does not know which fields are secret, only how a given secret is kept.
3. **A new kind of crate: with IO.** `speedwave-secret-store` and `speedwave-fs` do file IO, so they are not leaf crates without IO like `crates/access-policy` and `crates/speedwave-crypto`. They may depend on `speedwave-crypto` and `speedwave-fs`, never on `speedwave-runtime`. `speedwave-migrations` depends on `speedwave-runtime` and on the new crates; the dependency on runtime stays for `consts`, `plugin::PluginManifest` and `secret_store::builtin_secret_fields`.
4. **File primitives.** `crates/speedwave-fs` has `src/perms.rs` (the former `fs_perms.rs`: owner-only permissions, atomic and durable writes, the file lock, the fsync helpers), `src/tree.rs` (`ensure_tree` and `check_tree`, the recursive mode repair and check of one root) and `src/names.rs` (`validate_project_name`, `validate_slug`, `is_valid_slug`, the slug pattern). Callers import the items as `speedwave_fs::<item>` (its modules are private and `lib.rs` re-exports them); runtime has no `fs_perms` re-export or alias. `speedwave_runtime::api::validation::validate_project_name` and `speedwave_runtime::api::plugin::is_valid_slug` remain as `pub use` of the `speedwave-fs` functions, so the rule has one home, `speedwave_fs::is_valid_slug`.
5. **One hex encoder.** `speedwave_crypto::hex_encode` (re-export of `crates/speedwave-crypto/src/hex.rs`) is the only one. `bytes_to_hex` of runtime `bundle.rs` is removed.
6. **Visibility.** An item is `pub` only as far as a real caller in another crate needs it. Use by a test is no reason for `pub`. The `test-support` feature of `speedwave-fs` (it gates `make_unreadable_for_test`) is enabled only where runtime already uses it, as a dev-dependency.
7. **What does not change.** The `.enc` format, the file names, the install key, `LEGACY_PATHS` and the behaviour described in ADR-116. [ADR-116](ADR-116-secret-store.md) stays valid for all of it; only the location of the code changed.

## Consequences

- The rule of ADR-116 item 1 is a crate boundary the compiler checks, and the store no longer depends on runtime.
- `speedwave-migrations` takes the store and the file primitives without going through runtime for them.
- Two more crates in the workspace, and a rule to keep them free of a dependency on runtime.

## Alternatives rejected

- **Keep the module and tighten `pub(crate)`.** Every runtime module still sees the store's items, and `speedwave-migrations` still reaches it through runtime.
- **Put the store into `speedwave-crypto`.** That crate is a leaf with no IO and builds for WASM; the store does file IO.

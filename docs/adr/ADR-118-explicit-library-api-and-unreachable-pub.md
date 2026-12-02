# ADR-118: Explicit library API and `unreachable_pub`

> **Status:** Accepted
> **Date:** 2026-12-01
> **Context:** SPEED-1073. `dead_code` does not report an item that a library crate exports, so unused and test-only code stayed in `crates/*`. SPEED-1072 showed the cost: `safe_default_policy` and `impl Default for ResolvedPiiPolicy` looked like a PII fallback while nothing in production called them.

## Context

`crates/speedwave-runtime/src/lib.rs` declared 58 `pub mod` and no private module, so every `pub` item inside was part of the crate's API as far as rustc was concerned and `dead_code` never looked at it. Most of those items had no caller outside the crate. The same held for `speedwave-fs` and `speedwave-pii-engine`, which exposed whole modules next to a flat `pub use`.

`unreachable_pub` reports a `pub` item that no other crate can reach. It is allowed by default[^1]. After such an item is narrowed to `pub(crate)`, `dead_code` reports it when nothing calls it.

## Decision

1. **A library crate exports only what another crate uses.** Its modules are private. `lib.rs` lists with `pub use` the items that another workspace crate, the CLI, Desktop, the proxy, a test in `tests/` or an example uses. An item that only its own crate calls is `pub(crate)` or private, and `dead_code` reports it when nothing calls it. Test-only code lives in the file's test module or in `#[cfg(test)] pub(crate) mod test_support` (`.claude/rules/engineering-principles.md`).
2. **`unreachable_pub = "warn"` is on in every library crate.** It is in the root `[workspace.lints.rust]` table and in the `[lints.rust]` tables of `crates/pii-engine`, `crates/access-policy` and `crates/speedwave-crypto`, which are built standalone. `clippy ... -D warnings` makes it an error.
3. **Binary crates do not carry it.** rustc reports every `pub` item of a binary crate, because no other crate can reach it, and `dead_code` already covers a binary. `desktop/src-tauri` and `containers/proxy` keep the table without `unreachable_pub`. `crates/speedwave-cli` is a binary crate inside the workspace, so it no longer inherits the root table (`[lints] workspace = true`) and has its own tables. The test `lint_tables_are_aligned` (`crates/speedwave-runtime/src/consts.rs`) compares the root table without `unreachable_pub` against the four binary-crate tables (`speedwave-cli`, `desktop/src-tauri`, `containers/proxy`, `crates/tauri-commands`) and the root table as is against the three library tables (`pii-engine`, `access-policy`, `speedwave-crypto`).
4. **`speedwave-runtime` exports through an `api` module.** Its callers use module-qualified names (`consts::data_dir()`, `lock::read`, `log_sanitizer::sanitize`, `binary::command`). A flat `pub use` at the crate root would put `read`, `write`, `command` and `sanitize` next to each other, and would let a function `data_dir` collide with the local variables named `data_dir` that its callers hold. `lib.rs` therefore has `pub mod api` with one `pub mod` per source module and a `pub use crate::<module>::{...}` that lists the used items. A caller writes `speedwave_runtime::api::consts::data_dir()`. The source modules stay private.
5. **The other library crates export flat.** `speedwave-fs` has no module-qualified callers worth keeping, so its modules `names` and `perms` are private and callers write `speedwave_fs::write_restricted_file`. This changes the import paths of [ADR-117](ADR-117-secret-store-and-file-primitives-in-own-crates.md) item 4; the decision of that ADR does not change.
6. **Items used on one platform are gated.** rustc reports an item that the code of the other operating system uses as dead on this one. Such an item carries the `cfg` of its callers, for example `#[cfg(any(target_os = "windows", test))]` when a test on every platform also calls it. An item behind the `audio-transcription` feature that only transcription code calls carries `#[cfg(feature = "audio-transcription")]`.

## Consequences

- A new `pub` item that no other crate uses fails `clippy` until it is narrowed. An unused `pub(crate)` item fails it too.
- A caller of the runtime crate adds an item to `pub mod api` in `lib.rs` before it can use it. The review of that line is the review of the API.
- Callers of `speedwave-runtime` write `api::` in their paths. The runtime crate has one more place to edit when a module gains an exported item.
- A non-test item that a platform-specific path uses needs a `cfg` on the other platform. Linux cannot check it: the crates refuse to build there, so `cargo clippy --target aarch64-apple-darwin` and `--target x86_64-pc-windows-gnu` are the local check.

## Alternatives rejected

- **`warnalyzer` or another external tool for unused `pub` items.** The SPEED-1073 decision is to use only the standard tools of each language.
- **Keep `pub mod` and rely on review.** That is the state that left 58 public modules and no signal for unused items.
- **A flat `pub use` for `speedwave-runtime`.** It collides, as in item 4, and needs about 480 names at the crate root.
- **`unreachable_pub` in the binary crates.** It reports every `pub` item there and adds no information over `dead_code`.

[^1]: rustc lint listing, "unreachable_pub", allowed by default: https://doc.rust-lang.org/rustc/lints/listing/allowed-by-default.html

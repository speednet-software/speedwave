---
paths:
  - 'crates/**/*.rs'
  - 'desktop/src-tauri/**/*.rs'
---

# Rust Style Rules

- Logging: use the `log` crate facade — see `.claude/rules/logging.md` for full rules
- `crates/speedwave-runtime/` is pure Rust — no Tauri coupling
- A library crate under `crates/` declares its modules private and exports with `pub use` in `lib.rs` only what another crate, a test in `tests/` or an example uses; `crates/speedwave-runtime/` exports through the `api` module of `lib.rs`. `unreachable_pub` is on in every library crate and off in binary crates (`speedwave-cli`, `desktop/src-tauri`, `containers/proxy`, `tauri-commands`), where rustc flags every `pub`

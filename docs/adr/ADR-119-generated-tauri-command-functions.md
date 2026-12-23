# ADR-119: Generated TypeScript functions for the Tauri commands

> **Status:** Accepted
> **Date:** 2026-12-01
> **Context:** SPEED-1073. Angular calls a Tauri command with `TauriService.invoke(cmd: string)` (`desktop/src/src/app/services/tauri.service.ts`), the name as text. Nothing links a command in Rust to its call in TypeScript, so a command nobody calls stays, and a call of a command that does not exist fails only at run time.

## Context

`desktop/src-tauri/src/main.rs` registers 174 commands in `tauri::generate_handler!`. Three of them (`e2e_chat_spawn`, `e2e_last_applied_effort`, `e2e_restart_app`) sit behind `#[cfg(feature = "e2e")]` and only the e2e suite calls them, through `desktop/e2e/helpers/tauri-invoke.ts`. The unused-code check of SPEED-1073 needs a TypeScript symbol per command so that Knip can report one that production code never calls. The e2e helper needs the list of valid names so that a wrong name stops `tsc`.

## Decision

1. **A narrow generator reads the handler list and writes one TypeScript file.** `crates/tauri-commands` (package `speedwave-tauri-commands`, a binary crate) parses `desktop/src-tauri/src/main.rs` with `syn`, finds the single `generate_handler!` list, resolves every entry to its function (a function of `main.rs`, `module::function`, or a `pub use` re-export such as `llm_cmd::discover_llm_models`) and writes `desktop/src/src/app/services/tauri-commands.generated.ts`. It reads the source text only and does not build Desktop, so it runs on Linux.
2. **The file has one exported function per command and a `CommandName` union.** A function is `export function getHealth<T = unknown>(tauri: TauriInvoker, ...rest: CommandRest): Promise<T>`, with `CommandRest = [args?: CommandArgs, options?: CommandOptions]`, and calls `tauri.invoke<T>('get_health', ...rest)`, so it forwards exactly the arguments it received and a spec asserting `toHaveBeenCalledWith('get_health')` still matches. `TauriInvoker`, `CommandArgs`, `CommandOptions` and `CommandRest` are declared in the file, structurally equal to `TauriService.invoke` and to `InvokeArgs` and `InvokeOptions` of `@tauri-apps/api/core`, and are not exported. The file imports nothing, so the e2e workspace, which has no Angular, can import `CommandName` from it. A call site `this.tauri.invoke<T>('x', a, o)` becomes `x<T>(this.tauri, a, o)`: the same generic, arguments and options, and a test that mocks `TauriService.invoke` keeps working because the function calls the service it is given. Argument and return types are not generated (SPEED-1073 scope).
3. **`@internal` marks a command only the e2e suite calls.** The directive is a doc comment line on the command function: `/// @internal <spec file>[, <spec file>]`. The generator rejects `@internal` without a spec name. It writes `/** @internal */` above the generated function, and Knip in production mode does not report an export with that tag[^1]. A command that Angular does not call and that has no `@internal` is reported by `make check-unused`. The three e2e commands carry the directive in `desktop/src-tauri/src/e2e_support.rs`; `grep -rn "@internal" desktop/src-tauri/src` is the register.
4. **`#[cfg(feature = "e2e")]` entries are always generated.** The file must not depend on the operating system or on a cargo feature. Any other `cfg` on a handler entry is a generator error, so a new condition forces a decision.
5. **`make generate-tauri-commands` writes the file (and formats it with prettier); `make check-tauri-commands` generates it and runs `git diff --exit-code` on it.** `make check-unused` depends on the check and on `make check-e2e-types`, which runs `tsc --noEmit` in `desktop/e2e`. `CommandName` is the type of the command argument of `invokeCommand` and `invokeOr`, so a name that is not in the list does not compile.
6. **Every call goes through the generated functions.** SPEED-1092 moved the 223 `invoke` call sites to them and removed the baseline entry of the file from `knip.jsonc`. The ESLint rule `no-restricted-syntax` in `desktop/src/eslint.config.cjs` fails a `tauri.invoke(...)` call in production code; specs and `src/app/testing/` are exempt. A call that picks one of several commands at run time chooses between the generated functions.

## Why not tauri-specta

A prototype of tauri-specta 2.0.0-rc.29 with Tauri 2.12.2 compiled and carried `@internal` into the generated TypeScript. It failed two requirements, both measured in the prototype (SPEED-1073 research note 11, not part of this repository): `collect_commands!` rejects a `#[cfg(...)]` on a list entry, which `main.rs` uses for the e2e commands, and it forbids 64-bit integer fields in exported types unless they are cast to `number`, with a loss of precision. It also needs `specta::Type` on every type in a command signature (about 138 types) and a second command list kept next to `generate_handler!`. Its value is typed signatures, which are out of scope here; the cost lands in `speedwave-runtime` and in `main.rs`.

## Why a narrow generator

The generator needs two facts from the source: the command names and one marker. `syn` parses both, and the crate has one dependency. The generated file does not constrain the types of the application, so no change reaches the runtime crate or the signatures of the commands.

The generator lives in `crates/` because the repository's tool and CI entry points run cargo on the root workspace. It is a binary crate with I/O, so it is not a leaf crate in the sense of ADR-117; it has no dependency on another workspace crate and nothing depends on it. A bin target of `desktop/src-tauri` would add `syn` to the application's dependencies, and Desktop does not build on Linux.

## Consequences

- A new command is in the generated file after `make generate-tauri-commands`; CI fails until the regenerated file is committed.
- A command that Angular does not call and that has no `@internal` fails `make check-unused`.
- `@internal` is allowed only on a command that an e2e spec calls, and names the spec. Review enforces it; the generator checks only that a name is present.
- A command re-exported from a nested module, a `cfg` other than `feature = "e2e"` and a path of more than one module level resolve or fail loudly: the generator reports the entry it cannot place.
- The `desktop/e2e` workspace imports a type from `desktop/src`, so its `tsconfig.json` has `rootDir` `..`.
- `crates/tauri-commands` is a workspace member listed in the `-p` lists of `test-rust`, `coverage-rust`, `check-clippy` and `lint`; `lane-test-windows.yml` hand-writes the same lists and does not include it (the agent token cannot push workflow changes), so Windows does not test it.

[^1]: Knip skips an export tagged `@internal` when it runs with `--production` (`getShouldIgnoreHandler` in `node_modules/knip/dist/util/tag.js`, Knip 6.49.0, the version pinned in `package.json`). The public documentation page for the tag was not checked.

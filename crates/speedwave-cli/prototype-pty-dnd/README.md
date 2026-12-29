# PROTOTYPE: PTY proxy for drag-and-drop in the CLI

Throwaway code on branch `prototype/cli-pty-dnd`. Not part of the workspace, not built by CI, never merged.

## Question

Can the `speedwave` CLI make a file dropped onto the terminal reach Claude Code in the container, by running the session under its own pseudoterminal and rewriting dropped host paths?

1. Does Claude Code attach a rewritten path (`/workspace/.speedwave/pastes/drops/...`) as `[Image #N]` or as a file?
2. What does terminal handling cost with `portable-pty` (raw mode, resize, Ctrl+C, restore) on macOS and on Windows ConPTY?
3. How do Terminal.app, iTerm2 and Ghostty deliver a dropped path (bracketed paste or not, quoting, trailing space)?

## What it does

`prototype-pty-dnd` wraps any command (default `speedwave`) in a new pty, so the CLI itself is unchanged: its `nerdctl exec -it` gets the wrapper's pty.

- Output is passed through byte for byte.
- Input is scanned for bracketed paste (`ESC[200~ ... ESC[201~`), and for an unbracketed chunk that starts with `/`, `'` or `"`. When every token of it (shell-split on Unix, double quotes on Windows, `file://` URLs decoded) is an existing absolute file, each file is copied to `<project-dir>/.speedwave/pastes/drops/<millis>-<n>-<sanitized name>` and the text is replaced with the container paths. Anything else is passed through untouched.
- Host terminal size is polled every 200 ms and forwarded to the pty.
- Raw mode is restored on exit and on panic; the child's exit code is returned.

The pastes dir is opened with plain `fs`, not `speedwave_runtime::api::pastes::open_pastes_dir`. A real implementation must use `PinnedDir`.

## Run (macOS)

From the speedwave repo root:

```sh
cargo build --manifest-path crates/speedwave-cli/prototype-pty-dnd/Cargo.toml
cd <your project dir>
<speedwave repo>/crates/speedwave-cli/prototype-pty-dnd/target/debug/prototype-pty-dnd
```

Options: `--project-dir DIR` (default: current dir, must be the dir the project mounts at `/workspace`), `--container-root PATH` (default `/workspace`), `-- CMD ARGS...` (default `speedwave`).

Log: `$PTY_POC_LOG`, else `$TMPDIR/pty-dnd-poc.log`. It records every input chunk longer than one byte, which includes pasted text and fast typing: delete it after the test.

## Known gaps

- Any typed or pasted text that is an existing absolute file path is copied into the project. A real implementation needs a rule for that (allowed locations, size cap, confirmation).
- Windows code (console VT modes, ConPTY, path splitting) was not compiled or run.
- No timeout for a paste whose end marker never arrives.

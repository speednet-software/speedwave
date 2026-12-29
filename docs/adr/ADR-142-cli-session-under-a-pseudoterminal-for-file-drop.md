# ADR-142: CLI session under a pseudoterminal for file drop

> **Status:** Proposed
> **Date:** 2026-12-29
> **Context:** A file dropped onto the terminal of a `speedwave` session pastes its host path, which does not exist in the container. The CLI ran `container_exec(...).status()` with the inherited terminal, so keyboard input and pastes went straight to `nerdctl exec -it` and the CLI had no place to turn a host path into a container path.

## Decision

1. **Behind the `cli_file_drop` feature flag the session runs under a pseudoterminal.** `Feature::CliFileDrop` (`crates/speedwave-runtime/src/feature_flags.rs`) is off by default and has a row in Desktop's Experimental features. `project_command::resolve_project` reads it from the machine settings into `ProjectContext::cli_file_drop`; `commands/session.rs::run_exec` runs the `container_exec` command through `pty_session::run` when the flag is on and both stdin and stdout are terminals, and through `Command::status()` as before otherwise. The `portable-pty` crate provides the pseudoterminal on macOS and ConPTY on Windows[^1][^2].
2. **The host terminal is in raw mode for the session.** `crossterm` sets and restores raw mode (on exit, on every error path through a drop guard and in a panic hook that runs before the CLI's own hook). Output passes byte for byte, window size changes are forwarded to the pseudoterminal, Ctrl+C reaches Claude Code as a byte, and the exit code of the process is the exit code of the CLI. On Windows `ENABLE_VIRTUAL_TERMINAL_INPUT` and `ENABLE_VIRTUAL_TERMINAL_PROCESSING` are set on the standard handles after the original console modes of both are saved, and both are restored on exit and in the panic hook.
3. **Only a paste event is a candidate.** A bracketed paste (`ESC[200~ ... ESC[201~`)[^3] or one input read without markers that is entirely path-like (at least 2 bytes, no control bytes, starts with `/`, `'` or `"`, on Windows also a drive letter). A single typed character is never copied. A start marker split between reads is held only from 3 bytes, so a single Esc is forwarded at once.
4. **A paste is replaced only when every token is an existing absolute regular file.** Tokens come from `shlex` on macOS and Linux and from a split on white space outside double quotes on Windows; `file://` URLs (with no host or `localhost`) are percent-decoded; an unclosed quote means no replacement. Leading and trailing white space of the paste stays. A paste whose tokens are not separated by single spaces only (a newline, a tab), or that has a word starting with `#` on macOS and Linux (`shlex` reads it as a comment), passes through unchanged, so no text is dropped or merged. Anything else passes through unchanged. There is no directory or size limit, as for a file dropped into the Desktop chat (ADR-094): the drop is an explicit act of the person.
5. **Copies go through `PinnedDir`.** `paste_store.rs` opens the directory only with `speedwave_runtime::api::pastes::open_pastes_dir`, writes `<name>.tmp` with `create_new_file` and makes it durable with `persist`. The source is a regular file that is not a symlink: `holds_file` reads `symlink_metadata`, and the copy opens it with `speedwave_fs::open_regular_file_no_follow` (`O_NOFOLLOW` and `O_NONBLOCK` on Unix, so a FIFO cannot block the open; `FILE_FLAG_OPEN_REPARSE_POINT` on Windows) and checks on the open handle that it is a regular file and no symlink or junction, so a OneDrive Files On-Demand placeholder, whose reparse tag is not a link, is still copied. The name is `<millis>-<counter>-<name>` with every character outside `[A-Za-z0-9._-]` replaced by `_`, capped, never ending in `pastes::UPLOAD_PART_SUFFIX` (the Desktop upload convention). The replacement text is the container path from `pastes::container_paste_path`, built on `consts::CONTAINER_WORKSPACE_DIR`.
6. **Logs carry counts and sizes.** The filter returns events (`Copied { files, bytes }`, `CopyFailed`) and the session logs only their fixed text, never a path, a name or content (`.claude/rules/no-user-content-in-logs.md`).
7. **The filter is a leaf module.** `paste_filter.rs` has no I/O: the file checks and the copy sit behind the `DropStore` trait, so the unit tests run it with a fake store on any platform.

## Consequences

- With the flag off nothing changes: the same `Command::status()` with the inherited terminal.
- The CLI crate depends on `portable-pty` 0.9, `crossterm` 0.29 (`windows` feature only), `shlex` 2.0 and `speedwave-fs`, and on `windows-sys` 0.101 on Windows, the version of `speedwave-runtime`.
- The copy runs on the input thread, so the keyboard waits until a large file is copied.
- A text paste of an absolute path to an existing file is copied like a drop, because a bracketed paste cannot tell them apart; the CLI never sweeps the files it copies.
- The pastes directory has a third writer, the CLI session; the contract of `open_pastes_dir` is unchanged.
- A paste of a path to an existing file copies that file into the project without a size or location limit.
- A paste whose end marker never arrives holds the input until it does: there is no timeout.
- An exit by signal is reported by `portable-pty` as code 1 with a signal name, so only exit code 137 raises the out-of-memory message in this mode.

[^1]: portable-pty documentation. <https://docs.rs/portable-pty/0.9.0/portable_pty/>
[^2]: Microsoft, "Creating a Pseudoconsole session". <https://learn.microsoft.com/en-us/windows/console/creating-a-pseudoconsole-session>
[^3]: xterm control sequences, bracketed paste mode (`CSI ? 2004 h`, paste start `CSI 200 ~`, paste end `CSI 201 ~`). <https://invisible-island.net/xterm/ctlseqs/ctlseqs.html>

# ADR-147: Codex harness plugin: app-server, user config, ChatGPT login through a host callback relay

> **Status:** Proposed
> **Date:** 2026-12-31
> **Context:** ADR-143 made a harness a plugin plus an adapter in its own container. Codex is the second harness. It signs in to a ChatGPT subscription through a browser redirect to a server that Codex starts on `127.0.0.1:1455` inside the container, which the browser on the host cannot reach[^1]. It can also use an OpenAI API key. This ADR records the choices of the Codex plugin as a whole. Nothing here was verified against a live Codex login yet.

## Decision

1. **`codex app-server`, not `codex exec`.** The adapter (`crates/codex-adapter`) steers `codex app-server` over JSON-RPC lines on stdio, so threads, turns, items, resume, fork and `skills/list` map to the harness protocol. A one-shot `exec` would need a process per turn and gives no control channel.
2. **User config, not project config.** The adapter writes `$CODEX_HOME/config.toml` before it starts the server (`crates/codex-adapter/src/user_config.rs`): provider `speedwave` on `SPEEDWAVE_RESPONSES_BASE_URL`, the caller token by `env_http_headers`, telemetry off, the hub as MCP server. A `.codex/config.toml` in the project directory is not used, because the agent writes `/workspace` and a repository must not choose the provider.
3. **The ChatGPT subscription is bound to the preinstalled image**, as in ADR-143 decision 4. `harness/trust.rs::TRUSTED_HARNESSES` names the slug `codex` and the image Speedwave builds from `containers/Containerfile.codex`. A plugin that only declares the slug gets no subscription route.
4. **The API key stays in the core and the proxy swaps it.** The harness container holds the caller token only. The proxy route for `openai_api_key` adds the key on the way out (ADR-145 decision 4). The ChatGPT token Codex stores in its own home is the one credential in the harness container, as the Claude Code token is for Claude.
5. **The login callback is relayed on the host.** The manifest field `login.callback` (`port`, `path`) names the redirect of the harness login server, and `login.source` names the argument of `speedwave login` (`anthropic`, `chatgpt`). `oauth_login::relay_login_callback` listens on the host loopback on that port while the login runs, accepts one `GET` on that path with a bounded query of printable ASCII, and passes path and query to `127.0.0.1:<port>` in the container through `container_exec_piped` with bash `/dev/tcp`, so the image needs no extra tool. The target goes over stdin, so the authorization code is in no process list and in no log. When the host port is taken, the person pastes the address the browser ended on; the host is ignored and port and path must match.
6. **`speedwave login <source>` has a mandatory source.** Without one, or with an unknown one, the command lists the registered sources and exits 2. `speedwave login anthropic` is the former `speedwave login`. This is a breaking change of the CLI.

## Consequences

- Codex takes `127.0.0.1:1455` and the path `/auth/callback` from its source at tag rust-v0.180.0[^1]. The same file falls back to port 1457 when 1455 stays busy inside the container; the relay forwards only to the manifest port, so a fallback login is not delivered.
- `speedwave login chatgpt` needs a running Codex container for the project. The core cannot start one yet: `commands/login.rs::harness_container_for_login` returns "the harness container of Codex cannot be started yet". Once the selection and bring-up of a second harness exists, that function resolves the project's container for the given plugin, starts it, and returns the same kind of handle as `session::bring_up` (container name and the detector lifetime).
- In paste mode the pasted-address reader shares the terminal with the `exec -it` client of the login. Whether the two lose or steal bytes is not verified.
- `Interactive::login` still exports `ANTHROPIC_BASE_URL` for every harness. Whether that is harmless for Codex is not verified.
- Open: how a project selects its harness, and the live run of `codex login` through the relay on macOS and Windows.

[^1]: OpenAI Codex, `codex-rs/login/src/server.rs` at rust-v0.180.0: `DEFAULT_PORT` 1455, `FALLBACK_PORT` 1457, redirect `http://127.0.0.1:{port}/auth/callback`, bind on `127.0.0.1`. <https://github.com/openai/codex/blob/rust-v0.180.0/codex-rs/login/src/server.rs>

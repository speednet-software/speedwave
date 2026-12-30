# ADR-017: Claude Code in Container via entrypoint.sh

> **Status:** Accepted
> **Context:** Claude Code must never run on the host; it runs inside the hardened, token-free container and Speedwave manages its full lifecycle.

## Decision

Claude Code is installed inside the container — at image build time and, as a fallback, at first start by `entrypoint.sh` — never on the host. The version is pinned by Speedwave and cannot be changed by users.

## Why

- Host installation would bypass every container security control (read-only filesystem, `cap_drop: ALL`, `no-new-privileges`, no tokens, no container socket) — see ADR-009.
- Users do not need Claude Code on the host; Speedwave owns the install/update/run lifecycle.
- Pinning a concrete semver (never "latest"/"stable") keeps every user of a project on the same version.

## Installation mechanism

- A reusable installer script is the SSOT used by both the build-time Containerfile and the runtime fallback — `containers/install-claude.sh`, invoked from `containers/Containerfile.claude`.
- The pinned version lives in one constant, `crates/speedwave-runtime/src/defaults.rs::CLAUDE_VERSION`. A test enforces it is a concrete semver, not "latest"/"stable".
- At build time the version is passed as a `CLAUDE_VERSION` build arg; at runtime `render_compose` injects it as an environment variable (`containers/compose.template.yml` consumes `CLAUDE_VERSION`).
- The official native installer downloads the binary from GCS and verifies its SHA256 against a version-pinned manifest;[^1] `DISABLE_AUTOUPDATER=1` prevents in-container auto-update after the pinned install.[^2]

**Accepted residual risk (CWE-494):** the bootstrap script is fetched over TLS (`--proto '=https' --tlsv1.2`) without hash verification — identical to rustup, nvm, and homebrew (unverified). Hash-pinning the bootstrap is operationally fragile (it changes independently of Claude Code versions). Mitigated by: official Anthropic installer, TLS transport, installer-side binary SHA256 check, and container isolation. See `containers/install-claude.sh`.

## Runtime behavior flags

User-overridable defaults live in `crates/speedwave-runtime/src/defaults.rs::base_env()` (overridable via `claude.env.<VAR>` in `.speedwave.json` or `~/.speedwave/config.json`):

- `CLAUDE_CODE_ENABLE_TELEMETRY=0` — disables upstream telemetry.[^3]
- `DISABLE_AUTOUPDATER=1` — prevents in-container auto-update after the pinned install.[^2]
- `IS_SANDBOX=1` — signals a sandboxed environment so `--dangerously-skip-permissions` is accepted regardless of effective UID.[^4] Both supported platforms (macOS Lima, Windows WSL2) run the container as UID 1000, so the root-user check already passes; this is defense-in-depth (see ADR-026).
- `CLAUDE_CODE_NO_FLICKER=1` — enables the alt-screen / differential (focus-view) renderer, mitigating PTY write-side backpressure that froze long streaming sessions in the CLI.[^5]

Speedwave deliberately does **not** set `CLAUDE_CODE_EFFORT_LEVEL`. The env var outranks the user's in-session `/effort` and the persisted `settings.json`,[^6] so pinning it (even to `auto`) blocks the user from changing effort — `/effort max` reports "Not applied: env override". Omitting it lets Claude Code use the model's own default effort while keeping `/effort` working and persisted to `settings.json` (see ADR-022). A compose test asserts the var is absent from the `claude` service environment.

## Persistent state

Claude Code's binary and user data persist across container rebuilds via a per-project mount of `~/.speedwave/claude-home/<project>/` at the container home (`/home/speedwave`, read-write). The volume survives Speedwave updates; Claude Code is re-installed only when `CLAUDE_VERSION` changes in a new release.

## Custom output style

`containers/entrypoint.sh` symlinks (does not copy) the bundled "Speedwave" output style into `~/.claude/output-styles/Speedwave.md`. The symlink keeps the resources mount read-only and auto-updates on a new Speedwave version, while leaving any user-created styles in that directory intact.

## Onboarding pre-seed (`~/.claude.json`)

`containers/entrypoint.sh` creates `~/.claude.json` only when it is absent; into an existing file it merges only the missing flags below and leaves every other key untouched. It always pre-accepts the `/workspace` trust dialog, with or without credentials. The `hasCompletedOnboarding` / `installMethod: native` fields are written **only when credentials are valid** — i.e. `~/.claude/.credentials.json` exists and is a complete JSON object. When credentials are absent those fields are omitted, so Claude Code still shows the login wizard on the next start. See ADR-052.

## Rejected alternatives

- **Install on the host** — bypasses all container security controls (ADR-009) and gives Claude Code unrestricted host access.
- **`npm install -g @anthropic-ai/claude-code`** (used in v1) — the npm package was deprecated in favor of the native installer; v2 uses the native installer only.

## Amendment (2026-12-29, [ADR-143](ADR-143-harness-plugins-and-the-harness-protocol.md)): the version pin is plugin data

The pin is no longer `defaults.rs::CLAUDE_VERSION`. It is `version_pin` in `crates/speedwave-runtime/harnesses/claude-code/plugin.json`, read through `harness::claude_code_version()`, and the image build arg `CLAUDE_VERSION` still carries it. The Claude Code half of `containers/entrypoint.sh` (resource links, `settings.json` merge, status line, output style, `mcp-config.json`, plugin installs) moved to `harnesses/claude-code/container/setup.sh`, which the entrypoint sources after its harness-neutral steps. The version skew warning moved to `harnesses/claude-code/container/prepare.sh`, which runs ahead of the secret export and the git transport. Statements above that name the constant or the entrypoint steps describe the state at the date of this ADR.

[^1]: Claude Code's release process publishes a `manifest.json` with per-platform SHA256 checksums, signed with an Anthropic GPG key; the native installer verifies the binary against it. https://code.claude.com/docs/en/setup#binary-integrity-and-code-signing

[^2]: `DISABLE_AUTOUPDATER=1` in the `env` key of `settings.json` disables the background auto-update check (`claude update` and `claude install` still work). https://code.claude.com/docs/en/setup#disable-auto-updates

[^3]: `CLAUDE_CODE_ENABLE_TELEMETRY` controls telemetry collection. https://code.claude.com/docs/en/settings#environment-variables

[^4]: `--dangerously-skip-permissions` is blocked when running as root or via sudo on Linux/macOS; the check is skipped automatically inside a recognized sandbox. https://code.claude.com/docs/en/sandboxing#troubleshooting

[^5]: `CLAUDE_CODE_NO_FLICKER=1` enables fullscreen rendering, an alternative render path on the terminal's alternate screen buffer that eliminates flicker and keeps memory flat in long conversations. https://code.claude.com/docs/en/fullscreen

[^6]: Claude Code resolves settings with environment variables taking precedence over `settings.json`; `CLAUDE_CODE_EFFORT_LEVEL` is documented in the environment-variable reference. https://code.claude.com/docs/en/settings#environment-variables

---

- [ADR-009: Per-project isolation preserved](./ADR-009-per-project-isolation-preserved.md)
- [ADR-026: Linux rootless container user](./ADR-026-linux-rootless-container-user.md)
- [ADR-052: Anthropic OAuth login flow](./ADR-052-anthropic-oauth-login-flow.md)

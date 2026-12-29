# ADR-063: Generic HostBridge skeleton for host-side WebSocket relays

> **Status:** Accepted
> **Context:** The IDE Bridge was the only host-side WebSocket bridge in the Desktop process; new bridges (for plugins that pair a container worker with a desktop-side companion app) would have duplicated ~95% of its security-sensitive infrastructure.

## Decision

Extract the shared bridge skeleton — loopback TCP listener, `0o600` lock file under `~/.speedwave/<name>-bridge/<port>.lock`, UUID auth token with constant-time compare, Origin/subprotocol policy, watchdog, graceful shutdown — into one audited `HostBridge` type. It supports two connection modes: **Endpoint** (one client, the handler runs for the connection lifetime — used by the IDE Bridge to proxy to the upstream IDE or answer MCP stubs) and **Pairing** (two declared roles connect and the bridge relays every text/binary frame between them verbatim, with a per-frame size cap that closes the pair with WebSocket status 1009).

## Why

- One place to get the security model right: every hand-rolled `0o600` lock file is a place to get permissions wrong, so the skeleton (TCP + lock file + UUID + Origin/subprotocol + watchdog) lives in a single audited module. Adding a third bridge is handler logic only, not a re-implementation of the relay.
- Two auth transports are needed: a request **header** for worker/Node clients that can set arbitrary upgrade headers, and a `?token=` **query parameter** for browser clients, which the WebSocket API forbids from setting custom upgrade headers[^1].
- Origin policy follows from the transport: `RejectIfPresent` (the historical IDE Bridge rule — Claude Code and the `ws` Node client never send Origin, so its presence implies a browser CSRF attempt (unverified)) versus `AcceptIfAuthIsQueryParam` (a browser client is allowed only when it authenticated via query param; a header-auth worker that also carries Origin is a forged combo and is rejected).
- The lock file uses an atomic create-temp-then-rename write, which closes the short window where a partial write could expose the file if directory permissions were ever weakened. A watchdog re-creates the lock file (default every 5 s) if it is deleted, mirroring the IDE Bridge's behaviour.
- Pairing collisions are refused at the HTTP layer with 409 Conflict[^2] before the upgrade, because WebSocket Close frames are only meaningful after a successful opening handshake[^3] — so a third or same-role connection cannot be refused with a close code.
- A `pair_id` generation counter prevents a race where a very fast pair disconnect would clear the active slot after the main loop had already recorded a new pair.
- The skeleton accepts each TCP connection and runs its WebSocket handshake in a separate task with a 5 s timeout and at most 16 handshakes in flight per bridge (`HANDSHAKE_TIMEOUT`, `MAX_IN_FLIGHT_HANDSHAKES` in `desktop/src-tauri/src/bridges/host_bridge.rs`), so one silent connection blocks neither later clients nor `stop()`; under `RoleCollisionPolicy::Reject` the same-role 409 check reserves the role under the pairing-state mutex, so parallel handshakes of one role yield one pair slot and one 409 (under `EvictOlder` the newer connection evicts the older one). When a pair becomes active between a handshake callback and the slot being occupied (possible with parallel handshakes), the late connection is closed after the upgrade and a `PairBusy` event is emitted, because the 409 is only possible before the upgrade (see `occupy_slot` in `desktop/src-tauri/src/bridges/host_bridge.rs`).

## Manifest options (stable port and persistent token)

For plugins that pair a worker with an external app the user configures once, the manifest `host_bridge` block accepts a `preferred_port` (must be > 1023) that binds and hard-fails if busy — no random-port fallback, because a silent port change would invalidate the external app's saved URL with no signal to the user. A `persistent_token: bool` loads the UUID from `<data_dir>/plugin-state/<slug>/bridge-token` (chmod `0o600`) instead of regenerating it per session; uninstall removes the whole `plugin-state/<slug>/` so reinstall regenerates the token. Validation rejects `persistent_token` without `preferred_port`, since the companion app's saved URL would go stale on every restart anyway. The persistence threat-model delta is small: the secret lives in a `0o600` file inside an owner-only `0o700` directory, and an attacker with read access there already has read access to the user's home.

## Where it lives in code

- Generic skeleton (`HostBridge`, `ConnectionMode`, `AuthScheme`, `OriginPolicy`, `PairingConfig`, `RoleCollisionPolicy`, `new_with_options`) — `desktop/src-tauri/src/bridges/host_bridge.rs` (~1389 LOC of implementation plus 64 test functions spanning ~1715 lines)
- IDE Bridge, refactored to `ConnectionMode::Endpoint` — `desktop/src-tauri/src/bridges/ide_bridge.rs` (its 43 test functions — 38 synchronous, 5 async — pass unchanged after the refactor; the old top-level `desktop/src-tauri/src/ide_bridge.rs` was removed)
- Per-plugin bridge built from a manifest `host_bridge` block, including `translate_collision_policy` — `desktop/src-tauri/src/bridges/plugin_host_bridge.rs`
- Manifest schema (`HostBridgeManifest`: `roles`, `collision_policy`, `preferred_port`, `persistent_token`) and validation — `crates/speedwave-runtime/src/plugin.rs`
- Owner-only `0o700` directory helper added for the bridge lock dirs — `set_owner_only_dir` in `desktop/src-tauri/src/fs_perms.rs`
- Module index and bridge manager wiring — `desktop/src-tauri/src/bridges/mod.rs`, imports in `desktop/src-tauri/src/main.rs` and `desktop/src-tauri/src/reconcile.rs`

## Rejected alternatives

- Duplicating the IDE Bridge skeleton per new bridge — multiplies the security surface (each new `0o600` lock file is another chance to get permissions wrong) and scatters the threat model across modules.
- Random-port fallback when `preferred_port` is busy — silently invalidates a companion app's saved URL with no signal to the user; the bridge hard-fails instead.

## Related

- ADR-062 — Playwright host-gateway access, which uses the same `host.docker.internal` canonical alias the bridges expose to containers (`docs/adr/ADR-062-playwright-host-gateway-access.md`).

## Amendment (2026-12-10): host-only mode and the browser bridge (proposed with ADR-123)

1. **Host-only mode.** `HostBridgeConfigBuilder::host_only(true)` makes a bridge that only host processes reach. It binds `[::1]:0` and falls back to `127.0.0.1:0` only when the IPv6 bind fails, and reports which one it got (`BindMode::Ipv6`, `BindMode::Ipv4Fallback`, `HostBridge::bind_mode`). It never calls `host_bind_address()` and never touches the WSL mirror relay at start, in the watchdog or at stop, and its stale-lock cleanup (`cleanup_stale_host_only_lock_files`) probes the address the lock body names. `build()` rejects `host_only` together with `container_facing_lock`. `LockBodyContext` gains the bound `addr`, so a lock can carry `addr`, `port` and `token`. The two addresses are `compose/addressing.rs::HOST_ONLY_BIND_IPV6` and `HOST_ONLY_BIND_IPV4_FALLBACK`, next to `host_bind_address()`.
2. **The browser bridge is the second Endpoint-mode client of the skeleton**, next to the IDE Bridge: an instance named `browser` (lock directory `<data_dir>/browser-bridge/`), host-only, header auth `x-speedwave-browser-authorization`, `OriginPolicy::RejectIfPresent`, a new token per start, for the native messaging host of the browser extension ([ADR-123](ADR-123-browser-channel-and-pairing.md)).
3. **The IDE Bridge and the browser bridge never share a listener or a token.** The IDE Bridge token is mounted into the `claude` container on purpose; the browser bridge token reaches no container (`SecurityRule::NoBrowserBridgeMount`).

## Amendment (2026-12-29): plugin bridges per project and plugin

The "Manifest options (stable port and persistent token)" section and the rejected alternative "Random-port fallback when `preferred_port` is busy" no longer describe plugin bridges. Before, a plugin had one bridge for all projects, a manifest `preferred_port` that hard-failed when busy, and a token persisted per plugin when `persistent_token` was set. Now a bridge runs once per project and plugin. It starts with the project's stack, binds port 0 so the kernel picks the port, and runs until the plugin is disabled in the project, the project or the plugin is removed, or Desktop exits.

- **Lock and token:** `HostBridgeConfigBuilder::lock_dir` puts the lock in `<data_dir>/plugin-bridge/<project>/<slug>/<port>.lock`. The UUID token is persistent per project and plugin at `<data_dir>/plugin-state/<slug>/projects/<project>/bridge-token` (chmod `0o600`), so the saved token of the companion app stays valid. Removing the plugin removes `plugin-state/<slug>/`, and removing the project removes that project's directory under every plugin.
- **Port:** the port changes after every Desktop restart, so the UI shows the address of each bridge next to a `Copy` button and says to paste it into the companion app again. This replaces the hard failure on a busy fixed port, which a bridge shared by several projects could not keep anyway.
- **Manifest:** `preferred_port` and `persistent_token` still parse so older manifests load, but validation no longer checks them and Desktop does not use them.
- **Rejected:** one bridge per plugin on a fixed `preferred_port`. One port and one token cannot serve two projects that enable the same plugin, and the pairing slot admits one pair at a time.
- **Threat model:** the persistence delta is small. The secret lives in a `0o600` file inside an owner-only `0o700` directory, and an attacker with read access there already has read access to the user's home.

[^1]: The WebSocket `constructor(url, protocols)` accepts only a URL and an optional subprotocol list - no mechanism to set arbitrary request headers such as `Origin` or auth headers: https://websockets.spec.whatwg.org/

[^2]: HTTP 409 Conflict - "the request could not be completed due to a conflict with the current state of the target resource": https://www.rfc-editor.org/rfc/rfc9110.html#name-409-conflict

[^3]: RFC 6455 defines the Closing Handshake and Close frame status codes as part of an already-established connection (Sections 1.4, 5.5.1, 7): https://www.rfc-editor.org/rfc/rfc6455.html

# ADR-122: Browser channel and pairing

> **Status:** Proposed
> **Date:** 2026-12-10
> **Context:** RM-87100 (Epic RM-86955). The MCP endpoint of [ADR-121](ADR-121-browser-mcp-endpoint-in-the-desktop-process.md) needs a channel to the Speedwave extension in the person's browser. This ADR records the channel (native messaging host to a host-only `HostBridge`), how the extension and Desktop pair and authenticate, and the threat model with its residual risks. The frame format is [ADR-123](ADR-123-browser-protocol-contract-between-repositories.md).

## Context

- An MV3 extension reaches a local program only through native messaging: Chrome starts the host named in a manifest whose `allowed_origins` lists the extension, passes the caller's origin as the first argument and exchanges messages framed by a 32-bit length in native byte order, at most 1 MB from the host and 64 MiB to it[^1].
- `HostBridge` (ADR-063) is the one sanctioned host-side WebSocket relay (`.claude/rules/security.md`). Before this change it bound `host_bind_address()`, which on macOS is reachable from containers through the Lima gateway and on Windows NAT is the WSL adapter, and Endpoint-mode bridges get the WSL mirror relay (ADR-080). The IDE Bridge token is meant for the container; the browser channel must not be.
- The research behind this ADR (RM-86955: R8 sections 3 to 5, R11, R12, spikes S3 and S4) found that `[::1]` on macOS and under WSL mirrored networking is not reachable from the project containers (S3 test T2, S4), while `127.0.0.1` is reachable from the Lima VM on macOS (S3).

## Decision

### Channel

1. **Native messaging host `dev.speedwave.browser`.** `crates/browser-host` (binary `speedwave-browser-host`) is a relay with no logic and no secret. It resolves the data directory from its own location (`<data_dir>/browser/host/<exe>`), tries the locks in `<data_dir>/browser-bridge/` newest first, connects to `ws://<addr>:<port>/` with the token in `x-speedwave-browser-authorization` and no `Origin`, sends `host.hello` (the origin from `argv[1]` is display text only), then relays native messages to WebSocket text frames and back with the frame limits of [ADR-123](ADR-123-browser-protocol-contract-between-repositories.md). When Desktop cannot be reached it writes one `error {code: BROWSER_NOT_CONNECTED}` frame and exits. The name, the allowed extension ids and the header are `NATIVE_HOST_NAME`, `ALLOWED_EXTENSION_IDS` and `BRIDGE_AUTH_HEADER` in `crates/browser-protocol/src/consts.rs`.
2. **A separate host-only `HostBridge` instance.** `HostBridgeConfigBuilder::host_only(true)` (`desktop/src-tauri/src/bridges/host_bridge.rs`) binds `[::1]:0` and, only when that bind fails because IPv6 is unavailable (`AddrNotAvailable`, or address family not supported), `127.0.0.1:0`; any other bind error fails the start (`compose/addressing.rs::HOST_ONLY_BIND_IPV6`, `HOST_ONLY_BIND_IPV4_FALLBACK`), and reports which one it got (`BindMode::Ipv6`, `BindMode::Ipv4Fallback`). It never calls `host_bind_address()` and never touches the WSL mirror relay (start, watchdog, stop); its stale-lock cleanup probes the address the lock body names; `build()` rejects `host_only` together with `container_facing_lock`. The lock body context carries the bound address, so the lock holds `addr`, `port` and `token`. The browser bridge is its own instance: name `browser` (lock directory `<data_dir>/browser-bridge/`), Endpoint mode, header auth with `BRIDGE_AUTH_HEADER`, `OriginPolicy::RejectIfPresent`, no persistent token (a new UUID per start), a maximum frame of 8 MiB. The connection handler admits at most 8 live connections and closes one that sends no `host.hello` within 5 s, on top of the skeleton's 5 s handshake timeout and 16 handshakes in flight. The IDE Bridge and the browser bridge never share a listener or a token.
3. **The IPv4 fallback is visible.** A bridge in `BindMode::Ipv4Fallback` writes a `bridge.listening {mode: ipv4_fallback}` journal record ([ADR-124](ADR-124-page-reading-and-data-protection.md)) and a log line, and the integration's settings show a marker. The fallback is accepted on macOS and Windows because the other two layers stay: the bridge token is outside every container and the pairing key is not derivable from the channel (RM-86955 ticket 06).
4. **No token, port or lock of the bridge reaches a container.**
   - `fs_security.rs::protected_roots` lists `<data_dir>/browser-bridge` and the endpoint lock `<data_dir>/browser/mcp.lock.json`, so their modes are repaired and checked (directories 0o700, files 0o600). The whole `<data_dir>/browser` directory is not a protected root, because it holds the native host binary, which must stay executable.
   - `SecurityRule::NoBrowserBridgeMount` (`compose/security_check.rs`) rejects, for every service, a mount source equal to or below `<data_dir>/browser-bridge` or `<data_dir>/browser`, and a mount of the data directory itself, in short and long form, after normalising `.` and `..` segments.
   - `browser` is in `consts::BUILT_IN_SERVICE_IDS`, so a plugin with that slug (whose bridge would share the lock directory) is refused ([ADR-015](ADR-015-plugin-system.md) amendment).
   - The browser bridge is not a `HostBridgeRegistration`; the renderer writes nothing of it into `compose.yml`, the snapshot or a secrets slot (`compose/mod.rs::nothing_of_the_browser_bridge_reaches_a_rendered_output` plants a bridge lock with a sentinel token).
5. **The bridge lock is a plaintext secret for the length of a Desktop session.** It joins `mcp-os.lock.json`, `pii-ner.lock.json` and `bridge-token` as a named exception to the "no new plaintext secret file" rule of `.claude/rules/security.md`: the host process finds the bridge by it, and the token changes with every Desktop start.

### Pairing

6. **Pairing starts only from Desktop.** A command opens a window of 120 s, one window at a time, at most 5 failed or expired windows per hour. A `pair.request` outside a window gets `error PAIRING_NOT_STARTED`.
7. **ECDH P-256 with commit-then-reveal and a six-digit code typed into Desktop.** The extension makes a fresh key pair with WebCrypto[^2] and sends a commitment, `SHA-256(ext_pub || ext_nonce)`. Desktop answers with a new `pairing_id`, its public key (65-byte uncompressed SEC1 point[^3]) and a nonce. The extension then reveals its key and nonce, and Desktop checks the commitment. Both sides compute the shared secret `Z`, a transcript hash `T_pair` over the length-prefixed ids, origin, nonces and keys, the pairing key `K = HKDF-SHA-256(Z, salt = T_pair)`[^4] and the code, six digits from `SHA-256` over `T_pair`. The extension panel shows the code; the person types it into Desktop. A wrong code ends the window as failed. A right code makes Desktop write the pairing record and send `pair.done` with an HMAC proof; the extension stores `K` as a non-extractable key only after it verifies that proof. The functions are in `crates/browser-protocol/src/crypto.rs` (`commitment`, `verify_commitment`, `pair_transcript_hash`, `pairing_key`, `pairing_code`, `pair_done_proof`).
8. **Why the commitment.** Without it a process between both ends picks its key after seeing both sides and grinds a matching six-digit code in milliseconds. With the commitment sent before Desktop's key and nonce exist, it fixes its side before the values the code depends on are known; its chance is one in a million per window.
9. **The pairing key is derived, never stored, on the Desktop side.** Desktop's private scalar for a pairing is `derive_install_secret("browser-pairing-ecdh", pairing_id || counter)` (`speedwave_secret_store::SecretStore::derive_install_secret`, HKDF over the install key with its own info prefix `speedwave-install-secret-v1`, so no value equals a project-scoped `derive_token`), reduced to a valid P-256 scalar. The pairing record `<data_dir>/browser/pairings.json` (owner-only, atomic write) holds no secret: `K` is recomputed from the scalar, `ext_pub` and `t_pair`. Revocation from either side deletes the record and the extension's key. `error PAIRING_REVOKED` and `bye revoked` received before authentication are unauthenticated by design, because Desktop cannot recompute `K` after it deleted the pairing record, so any process on the other end of the native port can make the extension forget its pairing; this is the accepted risk of a process of the same user (residual risks). `K`, `Z` and private scalars never appear in a frame (`crates/browser-protocol/tests/generated.rs::no_frame_in_the_fixtures_carries_a_secret`).
10. **Mutual authentication on every connection.** After `auth.hello {pairing_id, ext_nonce}`, both sides compute `T_auth` over the full MAC inputs of `desktop.hello`, `ext.hello` and `auth.hello`, so a changed hello field fails the proofs. Desktop proves first (`auth.challenge`), the extension answers (`auth.response`, checked in constant time). Each direction then gets its own session key (`K_d2e`, `K_e2d`, `session_keys`), so a reflected frame does not verify. From `auth.ok` on every frame carries `seq` (per direction, from 0) and an HMAC-SHA-256 `mac`[^5]; a wrong value closes the connection.

### Registration

11. **Dev-only native host registration now.** When the integration starts, Desktop copies the host binary found next to its executable into `<data_dir>/browser/host/` and writes the manifest with `allowed_origins` of the dev extension id: on macOS into `~/Library/Application Support/Google/Chrome/NativeMessagingHosts/dev.speedwave.browser.json`, on Windows into `<data_dir>/browser/host/` with the `HKCU\Software\Google\Chrome\NativeMessagingHosts\dev.speedwave.browser` key pointing at it[^1]. The last Desktop instance that starts the integration owns the registration. Production installation, signing of the host binary and the store extension ids are RM-87104.

## Threat model

| Threat                                        | Who                                                  | Control                                                                                                  |
| --------------------------------------------- | ---------------------------------------------------- | -------------------------------------------------------------------------------------------------------- |
| A container connects to the browser bridge    | the agent after prompt injection, a worker, a plugin | `[::1]` bind, no WSL relay; the bridge token is in no container (item 4)                                 |
| The token reaches a container through a mount | a renderer bug, a plugin, a template change          | `NoBrowserBridgeMount`, `protected_roots`, reserved `browser` id, renderer test                          |
| A silent connection blocks the accept loop    | anyone who opens TCP to the port                     | skeleton handshake timeout and in-flight limit; handler limits of item 2                                 |
| A web page connects to the port               | any page in the person's browser                     | token in a header a page cannot set in a WebSocket handshake[^6], `Origin` rejected                      |
| A forged pairing request                      | a process of the same user holding the token         | pairing only from Desktop, window and rate limits, the code must match the one the extension panel shows |
| Pairing with a process in the middle          | a process of the same user that rewrites the lock    | commitment before reveal (item 8)                                                                        |
| A replayed or reflected frame                 | a process that sees the traffic                      | fresh nonces in `T_auth`, `seq`, one key per direction                                                   |
| A port taken after a Desktop crash            | a local process, also of another user                | the old token is useless after a restart; without `K` the impostor fails `auth.challenge`                |

## Residual risks

- A process running as the same user can read the bridge lock and connect as the host, and while the install key sits on disk (ADR-116, step 1) it can derive `K` and act as the extension.
- Frames carry a MAC but are not encrypted against a process of the same user that relays traffic through a rewritten lock; it reads page text.
- A person who types a code the extension panel did not show pairs a foreign client.
- The port is reachable before authentication by other users of the same machine and, on Windows, by processes in WSL distributions. In the IPv4 fallback the port is also reachable from the Speedwave VM, so from the project containers; the token and `K` remain the controls (RM-86955 ticket 06).
- RM-87098: a project directory that contains the data directory mounts it at `/workspace`, bridge lock included. That gap is wider than this integration (it also exposes `secret-store.key`) and out of scope here; `NoBrowserBridgeMount` rejects a mount of the data directory itself but not of its ancestor.

## Alternatives rejected

- **A listener of its own outside `HostBridge`** (Unix socket, named pipe). It adds a third kind of host listener with its own permissions model; the host-only option closes the reachability gap that motivated it (RM-86955 R11 section 6, ticket 06).
- **Sharing the IDE Bridge listener or token.** The IDE Bridge token is mounted into the `claude` container on purpose; sharing would hand the container the browser channel.
- **Comparing codes by eye, or sending the key in `pair.accept`.** A visual comparison is skipped under habituation, and a key in a frame passes through the host and the bridge (R12 Z12, ticket 05).
- **No IPv4 fallback.** Hosts with IPv6 disabled would have no integration at all; the fallback is visible and keeps two of three layers (ticket 06).

[^1]: Chrome native messaging: manifest fields (`name`, `path`, `type: "stdio"`, `allowed_origins`), manifest locations on macOS and the Windows registry key, the caller origin as the first argument, 32-bit length prefix in native byte order, 1 MB from the host, 64 MiB to the host: https://developer.chrome.com/docs/extensions/develop/concepts/native-messaging

[^2]: Web Cryptography API, ECDH with the P-256 curve and non-extractable keys: https://www.w3.org/TR/WebCryptoAPI/

[^3]: SEC 1, section 2.3.3, uncompressed elliptic curve point encoding: https://www.secg.org/sec1-v2.pdf

[^4]: HKDF (RFC 5869): https://www.rfc-editor.org/rfc/rfc5869

[^5]: HMAC (RFC 2104): https://www.rfc-editor.org/rfc/rfc2104

[^6]: The WebSocket constructor takes a URL and subprotocols only, no request headers: https://websockets.spec.whatwg.org/

# ADR-123: Browser protocol contract between repositories

> **Status:** Proposed
> **Date:** 2026-12-10
> **Context:** RM-87100 (Epic RM-86955). Desktop (this repository) and the Speedwave browser extension (the GitLab project `speedwave/browser-extension`) exchange frames through the channel of [ADR-122](ADR-122-browser-channel-and-pairing.md). The two ship on different schedules: the extension through the Chrome Web Store, Desktop through its own releases. This ADR records where the protocol is defined, how the other repository follows it and how versions stay compatible.

## Context

- The extension and Desktop update independently. A Chrome Web Store item updates on its own schedule, and a rollback republishes the previous code under a higher version number[^1], so an extension version number says nothing reliable about what the code speaks.
- A frame carries a MAC over its fields ([ADR-122](ADR-122-browser-channel-and-pairing.md) item 10). JSON has no canonical serialisation, so a MAC over re-serialised JSON breaks on a key order or whitespace difference between two implementations.
- JSON objects with duplicate names are interoperable only by convention; parsers differ on which value wins[^2]. A frame two parsers read differently is a frame two checks can disagree on.

## Decision

1. **One source of truth: the crate `speedwave-browser-protocol`** (`crates/browser-protocol`). It defines the envelope, every body type, the closed lists, the frame codec (`FrameSender`, `FrameReceiver`), version negotiation and the pairing and authentication crypto. It has no IO and no randomness of its own: nonces, ids and the install secret come from the caller.
2. **Generated artefacts with drift tests.** The crate's tests generate `crates/browser-protocol/schema/browser-protocol-v1.schema.json` (JSON Schema of every frame, `schema.rs::protocol_schema`) and three fixture files: `fixtures/crypto-v1.json` (fixed test-only private scalars, also as JWK, nonces, ids and origin, with the expected public keys, commitment, `Z`, `T_pair`, `K`, the code, all proofs, both direction keys and one MAC-ed frame), `fixtures/frames-valid.json` (one frame per type) and `fixtures/frames-invalid.json` (unknown envelope key, unknown body key, duplicate key, unknown type, bad MAC, wrong `seq`, a frame over the limit, each with the expected error code). `tests/generated.rs::the_schema_file_is_current` and `the_fixture_files_are_current` fail when a committed file differs from what the types produce; `SPEEDWAVE_REGENERATE=1` rewrites them.
3. **The extension repository pins a copy.** It commits the schema and the three fixture files with their hashes and runs all three through its own code: the crypto vector through WebCrypto, every valid frame through its parser, every invalid frame to its expected error. A protocol change lands here first and reaches the extension as a new pinned copy; nothing checks the two repositories against each other automatically.
4. **Envelope with the body as a string.** Every frame is one JSON object with exactly the keys `v`, `type`, `id`, `re`, `seq`, `session`, `body`, `mac`, all present. `body` is a JSON string holding the body object, so the MAC covers the exact bytes sent. The MAC input is `"speedwave-browser-frame-v1"` followed by each field as a 4-byte big-endian length and its UTF-8 bytes (`frame.rs::push_lp`, `mac_input`), absent values as the empty string and numbers in decimal. HMAC-SHA-256 under the direction key, base64url without padding.
5. **Strict parsing.** An unknown key in the envelope or in any body object, a duplicate key anywhere and an unknown frame type are `BAD_FRAME` and close the connection. The derived deserialisers reject them (`deny_unknown_fields`; nothing parses through an untyped JSON value). The one open-ended place is the `capabilities` string arrays of the two hello frames: a capability string the receiver does not know is ignored, so a new optional feature is announced there and needs no new protocol version. A repeated frame `id` is `BAD_FRAME` until `auth.ok`; after it the per-direction `seq` and the MAC rule out a replayed frame, so a receiver no longer tracks ids.
6. **Compatibility by protocol version and capabilities, both sides supporting the current and the previous version.** `PROTOCOL_CURRENT = 1`, `PROTOCOL_PREVIOUS = None` (no v0 exists) in `consts.rs`. Each hello carries the sender's `protocol_min` and `protocol_max`; `version.rs::negotiate` takes the highest common version and, without overlap, names the side to update (`UpdateSide::Extension` when the extension's maximum is lower, else `UpdateSide::Desktop`). There is no minimum extension version: a rollback in the store would defeat it[^1].
7. **Closed lists.** Frame types (`FrameType`), error codes (`ErrorCode`), event kinds (`EventKind`), `bye` reasons, session close reasons, channels and levels are closed enums in `codes.rs`. Codes go to logs; texts for the model and the person are built on the Desktop side. Origins in events are scheme, host and port only.
8. **Frame limits.** At most 512 KiB to the extension and 8 MiB to Desktop (`MAX_FRAME_TO_EXTENSION`, `MAX_FRAME_TO_DESKTOP`), both below Chrome's native messaging limits[^3]; a larger frame is `FRAME_TOO_LARGE`. v1 has no chunking; it arrives later as a capability.

## Consequences

- RM-86955 ticket 05 also says that Desktop does not open a session at a level whose enforcement the extension did not announce in `capabilities`. Stage 1 (P1) has one level, `Level::View`, which every extension that speaks v1 enforces, so v1 announces no level and `session.open` always carries `view`. The check is deferred to the issue that adds a second level (P2, RM-87102): that issue adds the capability string the extension announces and the refusal in Desktop. Done in RM-87102: the extension announces `level.browse` (`CAPABILITY_LEVEL_BROWSE`) and Desktop opens a session at `browse` only on a link that announced it ([ADR-125](ADR-125-browser-browsing-level.md) point 9).
- A field added to a body is a protocol change: a new version or, for optional behaviour, a capability. This is slower than "ignore unknown fields" and is the price of one reading of every frame on both sides.
- The extension repository depends on this crate through committed files, not through a package. Updating the copy and its hashes is a manual step in the extension repository.

## Alternatives rejected

- **Ignore unknown fields** (SUMMARY of RM-86955): it lets two implementations disagree about a frame without either noticing. Refusal was decided in RM-86955 ticket 05, with `capabilities` as the extension point.
- **Canonical JSON for the MAC**: both sides would have to implement the same canonicalisation; the body as a string avoids it.
- **A minimum extension version enforced by Desktop**: a store rollback publishes old code under a higher number[^1].
- **The schema written by hand in the extension repository**: two sources that drift.

## Amendment (2026-12-15): the extension lives in this repository (RM-87402)

1. **One repository, no pinned copy.** The extension moved from the GitLab project `speedwave/browser-extension` into `browser-extension/` of this repository, with its history. This replaces item 3: there is no copy of the schema and fixtures, no `PIN.json` and no hashes. The extension's tests (`browser-extension/test/protocol-fixtures.test.ts`, `protocol.test.ts`, `flow.test.ts`) read the schema and the fixture files from `crates/browser-protocol/`, and so does its build: `src/sw/sites.ts` imports the fixed denylist from `fixtures/sites-v1.json`. The tests still run the crypto vector through WebCrypto, every valid frame through the parser, every invalid frame to its expected error and every case of the sites fixture through the site matching.
2. **CI checks both sides together.** The `browser-extension` lane of `test.yml` (`lane-browser-extension.yml`, in `ci-gate.needs`) runs `npm ci --ignore-scripts` and `npm run check` in `browser-extension/` on every pull request that changes `browser-extension/` or `crates/browser-protocol/`. A protocol change that regenerates the schema or a fixture and leaves the extension behind fails `ci-gate`, so the protocol change and the extension's follow-up land in one pull request. This replaces "nothing checks the two repositories against each other automatically" in item 3 and the consequence that updating the copy is a manual step in the extension repository.
3. **Unchanged:** the extension and Desktop still ship on different schedules (the Chrome Web Store and Desktop releases), so the version negotiation and capabilities of item 6 still apply.

[^1]: Chrome Web Store rollback: "A rollback requires a new version number under which the previous version of your extension will be re-published": https://developer.chrome.com/docs/webstore/rollback

[^2]: RFC 8259, section 4: names within an object SHOULD be unique, and implementations differ when they are not: https://www.rfc-editor.org/rfc/rfc8259#section-4

[^3]: Chrome native messaging: at most 1 MB for a message from the host and 64 MiB for a message to the host: https://developer.chrome.com/docs/extensions/develop/concepts/native-messaging

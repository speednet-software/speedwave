# Remote protocol

> Status: beta. This protocol may change before it is declared stable.

The remote protocol connects a remote client, such as a phone, to Speedwave Desktop. The client reads and drives the same chats as the Desktop window: it lists projects and tabs, opens and closes a tab, reads history, follows the live answer, sends a message, sets the queue, stops a turn, answers the agent's question and changes the model and effort. In version 1 the server is Desktop.

This guide describes the protocol. It does not define it: the Rust crate `speedwave-remote-protocol` (`crates/remote-protocol`) is the definition, and when this guide and the crate differ, the crate wins. The design decisions are in [ADR-148](../adr/ADR-148-remote-protocol.md). The values in the examples below come from the fixture files of the crate and are test-only; the keys in them protect nothing.

## Transport

The transport is WebSocket. Each frame is one text message that holds one UTF-8 JSON object. The protocol does not depend on the address of the server. A client finds the address and port in the QR code that Desktop shows.

## Envelope and stages

A connection has two stages. Every key of every object is present; an absent value is `null`.

In the `handshake` stage, before `auth.ok`, a frame is plain:

```json
{
  "v": 1,
  "type": "auth.proof",
  "id": "c2",
  "re": "s1",
  "body": { "proof": "q7ERDgA2BLkwY-stW4p5TT0DkICjTrPHeBbG8Zhi0jw" }
}
```

`v` is the protocol version, `id` identifies the frame, `re` is the `id` of the frame it answers or `null`, and `body` is a JSON object. A server answers a client request with `re` equal to the request's `id`; frames the server pushes have `re: null`. In the handshake stage each frame is at most 4096 bytes, and an `id` is not used twice.

From `auth.ok` on (the `auth.ok` frame included) the outer frame has three keys:

```json
{
  "v": 1,
  "seq": 0,
  "ct": "p4ZsSBMUn-rIHGNpWNaIOH1r13jDxODWeaPQ269B6FixUEXaS469UwUxt3j-GpMf34gizcujU3IYwKCJzebe8CN1lUVKp-6WyIuXPloPKde4ugBbQ_6SYEES0SV_YNtMzIioV7oFVdHFkQEbIg"
}
```

`ct` is the base64url text, without padding, of the encrypted inner frame. After decryption the inner frame has the keys `type`, `id`, `re` and `body`:

```json
{
  "type": "auth.ok",
  "id": "s3",
  "re": null,
  "body": { "level": "full", "server_name": "MacBook Kamila" }
}
```

A relay sees the size and the order of the frames of this stage, not their type. A session frame is at most 4 MiB (4,194,304 bytes), counted on the outer text.

Parsing is strict. An unknown key in an outer or inner frame or in any body object, a missing key, a repeated key, an unknown frame type and an unknown value of a closed list make the frame invalid (`BAD_FRAME`), and the receiver closes the connection. The one open place is the `capabilities` arrays of the two hello frames: an entry the receiver does not know is ignored. A frame type of the other stage (a session type in a plain frame, an encrypted frame before `auth.ok`, a plain frame after `auth.ok`) and a frame type sent in the wrong direction are invalid too. A JSON array where an object is required is invalid as well, in an outer frame, an inner frame and a body. Before `auth.ok` each receiver also checks the order of its own direction: the server takes `client.hello` first and `auth.proof` and `pair.request` only after it, the client takes `server.hello` first and `pair.done` and `auth.confirm` only after it, and `error` and `bye` are allowed at any point; a frame out of that order is invalid (`BAD_FRAME`), and so is a second hello. The order across the two directions, for example `auth.confirm` after `auth.proof`, is for the server and client to enforce. The receiver does not count handshake frames either, so a server or client closes the connection after the first failed `auth.proof` or `error`. A server or client also uses one sender per direction key and connection: `AeadKey` is neither `Clone` nor `Copy` and is moved into the sender or receiver, so the compiler refuses a second one from the same key value. `session_keys` takes the ephemeral secret by value, so a second derivation needs a second handshake. A second sender can still come from copied key bytes (`AeadKey::as_bytes` and `from_bytes`) or from direct use of the public `seal` function with a `seq` the caller picks; either restarts at `seq` 0 and repeats nonces, which stays the adapter's duty. There is no chunking in version 1.

## Pairing and authentication

A client pairs once and then authenticates on every connection.

### Pairing

1. Desktop opens a pairing window (120 seconds) and shows a QR code of kind `pair` (see "QR code"). The code carries a `pairing_id`, a one-time `pair_secret` and the Desktop public key `desktop_pub`.
2. The client connects and sends `client.hello` with `mode: "pair"` and that `pairing_id`. Desktop answers `server.hello`.
3. The client sends `pair.request` with `method: "qr"`, its `install_id`, `device_name`, `device_kind`, `device_pub` and a `proof` that it knows `pair_secret`. Desktop asks the person to allow or reject the device.
4. On allow, Desktop sends `pair.done` with its own proof. The client checks it; that proves Desktop holds the private key that matches the `desktop_pub` of the QR code. The server then ends the connection.

A rejected request ends with the error `PAIRING_REJECTED`; no decision within the window ends with `PAIRING_EXPIRED`. A client that does not know a valid `pair_secret`, or connects with no pairing window open, gets `PAIRING_UNAVAILABLE`. A Desktop that holds 10 pairings (`MAX_PAIRINGS`) answers a correct proof with `PAIRING_LIMIT_REACHED`.

The pairing frames are plain. An observer on the same network sees the device name, the device kind and the public keys; without the `pair_secret` of the QR code the observer cannot pair a device.

A `device_name` has 1 to 64 characters and no control character and no Unicode format character (general category Cf). The Cf characters include the bidirectional controls U+202A to U+202E and U+2066 to U+2069, the zero-width characters U+200B to U+200D, U+2060 and U+FEFF, and the soft hyphen U+00AD, which could reorder or hide text in the prompt that asks the person to allow the device. The list of Cf ranges is the one of Unicode 16.0.0. The `pattern` of `DeviceName` in the schema excludes the control characters and the Cf characters of the Basic Multilingual Plane. The Cf characters outside it (U+110BD, U+110CD, U+13430 to U+1343F, U+1BCA0 to U+1BCA3, U+1D173 to U+1D17A, U+E0001, U+E0020 to U+E007F) cannot be written in an ECMA pattern without the `u` flag, so only the code refuses them; a client applies the full rule itself, and `frames-invalid.json` holds the refused forms.

### Authentication

The client connects again with `client.hello` in `mode: "auth"` and `pairing_id: null`. The hello carries no identifier of the pairing or the device, so an observer cannot tell that two connections come from the same phone.

```json
{
  "v": 1,
  "type": "client.hello",
  "id": "c1",
  "re": null,
  "body": {
    "protocol_min": 1,
    "protocol_max": 1,
    "app_version": "1.0.0",
    "capabilities": [],
    "mode": "auth",
    "pairing_id": null,
    "client_nonce": "oaKjpKWmp6ipqqusra6vsLGys7S1tre4ubq7vL2-v8A",
    "eph_pub": "BDwGscf8aZzNd2QfRvDASSz9dr94Tk7Rlo8Trh1kZWjLrpC0j3z0rP3k_AmxJMQkrrpm9gSu8YxyAb4GJyuQWJk"
  }
}
```

The order is `client.hello`, `server.hello`, `auth.proof` (client), `auth.confirm` (server), `auth.ok` (server, the first encrypted frame). The `auth.proof` is an HMAC under the pairing key over the hash of the exact bytes of both hello frames, so it is tied to this connection's two nonces and two ephemeral keys. The server checks the proof against the key of each pairing it holds. When none matches it sends a plain `error` with `AUTH_FAILED` and closes the connection. The client checks `auth.confirm` before it accepts `auth.ok`; a wrong proof means the client closes the connection.

Before `auth.ok` the server tells an unauthenticated peer only `BAD_FRAME`, `FRAME_TOO_LARGE`, `UPDATE_SERVER`, `UPDATE_CLIENT`, `AUTH_FAILED` and `PAIRING_UNAVAILABLE`. The name of the computer is first sent in `auth.ok`.

## Encryption

Keys and proofs use P-256 ECDH, SHA-256, HMAC-SHA-256 and HKDF-SHA-256. Every domain label starts with `speedwave-remote-`, so a key or a proof of another Speedwave protocol does not fit this one.

- Pairing key: `Z = ECDH(desktop_static, device_static)` and `K = HKDF-SHA-256(IKM = Z, salt = T_pair, info = "speedwave-remote-pairing-key-v1")`. `T_pair` is the SHA-256 of the label `speedwave-remote-pair-v1` and, each with a 4-byte big-endian length prefix, the pairing id, install id, device name, device kind, both public keys and the exact bytes of both hello frames.
- Session keys: each side adds a fresh ephemeral P-256 key (`eph_pub` in its hello). `Z_e = ECDH(client_eph, server_eph)`, and each direction key is `HKDF-SHA-256(IKM = K || Z_e, salt = T_auth, info = ...)` with `info` equal to `speedwave-remote-session-s2c-v1` (server to client) or `speedwave-remote-session-c2s-v1`. `T_auth` is the SHA-256 of `speedwave-remote-auth-v1` and the length-prefixed bytes of both hello frames. Both sides discard the ephemeral scalars after the agreement, so a later leak of `K` does not decrypt traffic recorded before it.
- Frame encryption: AES-256-GCM with the key of the direction, a 128-bit tag and a 96-bit nonce made of four zero bytes and `seq` as a big-endian 64-bit integer. The associated data is `speedwave-remote-frame-v1` followed by the decimal text of `v` and the decimal text of `seq`, each with a 4-byte big-endian length prefix. The plaintext is the inner frame.
- `seq` starts at 0 after `auth.ok`, separately per direction, and grows by one per frame. The receiver accepts exactly the expected value. A different `seq` and a tag that does not verify are both `BAD_TAG`, without telling them apart, and the receiver closes the connection. After a frame with `seq` equal to `MAX_SEQ` (9,007,199,254,740,991, which is 2^53 - 1) the sender sends no more frames on that connection.

The fixture `crypto-v1.json` holds the keys, the intermediate values and sealed frames for these formulas, so an implementation can check each step.

## Frame types

`C` is client to server, `S` is server to client. The level is the lowest device level that may send the request (`read` or `full`); the server checks it on every request. `error` and `bye` go both ways and are valid in both stages.

| Type              | Direction | Stage     | Level | Body                                                                                                           |
| ----------------- | --------- | --------- | ----- | -------------------------------------------------------------------------------------------------------------- |
| `client.hello`    | C         | handshake |       | `protocol_min`, `protocol_max`, `app_version`, `capabilities`, `mode`, `pairing_id`, `client_nonce`, `eph_pub` |
| `server.hello`    | S         | handshake |       | `protocol_min`, `protocol_max`, `server_version`, `capabilities`, `server_nonce`, `eph_pub`                    |
| `pair.request`    | C         | handshake |       | `method`, `install_id`, `device_name`, `device_kind`, `device_pub`, `proof`                                    |
| `pair.done`       | S         | handshake |       | `proof`                                                                                                        |
| `auth.proof`      | C         | handshake |       | `proof`                                                                                                        |
| `auth.confirm`    | S         | handshake |       | `proof`                                                                                                        |
| `auth.ok`         | S         | session   |       | `level`, `server_name`                                                                                         |
| `projects.list`   | C         | session   | read  | empty                                                                                                          |
| `projects`        | S         | session   |       | `projects`                                                                                                     |
| `tab.open`        | C         | session   | full  | `project`, `model`                                                                                             |
| `tab.opened`      | S         | session   |       | `project`, `tab_id`                                                                                            |
| `tab.close`       | C         | session   | full  | `tab_id`                                                                                                       |
| `tab.subscribe`   | C         | session   | read  | `tab_id`                                                                                                       |
| `tab.snapshot`    | S         | session   |       | `session`, `messages`, `older`, `turn`, `truncated`                                                            |
| `tab.unsubscribe` | C         | session   | read  | `tab_id`                                                                                                       |
| `tab.event`       | S         | session   |       | `tab_id`, `event`                                                                                              |
| `tab.closed`      | S         | session   |       | `tab_id`                                                                                                       |
| `history.page`    | C         | session   | read  | `tab_id`, `before`, `limit`                                                                                    |
| `history`         | S         | session   |       | `tab_id`, `messages`, `older`                                                                                  |
| `message.send`    | C         | session   | full  | `tab_id`, `text`                                                                                               |
| `queue.set`       | C         | session   | full  | `tab_id`, `text`                                                                                               |
| `queue.cancel`    | C         | session   | full  | `tab_id`                                                                                                       |
| `turn.stop`       | C         | session   | full  | `tab_id`                                                                                                       |
| `question.answer` | C         | session   | full  | `tab_id`, `tool_use_id`, `question_index`, `answer`                                                            |
| `model.set`       | C         | session   | full  | `tab_id`, `model`                                                                                              |
| `effort.set`      | C         | session   | full  | `tab_id`, `level`                                                                                              |
| `device.changed`  | S         | session   |       | `level`                                                                                                        |
| `ok`              | S         | session   |       | empty                                                                                                          |
| `error`           | both      | both      |       | `code`                                                                                                         |
| `bye`             | both      | both      |       | `reason`                                                                                                       |

Notes on the bodies:

- A tab is open in one project, and the connection follows one tab at a time: `tab.subscribe` of another tab replaces the earlier subscription. `tab.snapshot` carries the last at most 30 finished messages, the cursor `older` (or `null`), and the events of the running turn in `turn`. Live events follow in `tab.event`. A subscriber that fell behind gets a new `tab.snapshot` with `re: null`.
- `history.page.limit` is 1 to 30. `text` of `message.send` and `queue.set` is 1 to 1,000,000 bytes, `answer` is 1 to 12,288 bytes; a value outside the range makes the frame invalid.
- `message.send` during a running turn is answered with `SESSION_BUSY`; use `queue.set`, which replaces the one queued text of the tab. `tab.open.model: null` means the default model of the project.
- A message has `id`, `role` (`user` or `assistant`) and `blocks`. A block has a `type`: `text`, `thinking`, `tool` (with `tool_id`, `name`, `input_json` and `result`, which is `null` while the tool runs) or `image` (a placeholder with no data, the file stays on the computer).
- `ToolResult.truncated` and `tab.snapshot.truncated` say that the server shortened the content to fit the 4 MiB limit.
- `auth.ok.level` and `device.changed.level` are the device level in force. The protocol reports the read-only mode of a project (`read_only` in `projects` and in the session info); no frame changes it.

## Events

`tab.event.event` is an object whose `kind` is one of the following. The other keys depend on the kind.

| Kind                | Keys besides `kind`                                                                 |
| ------------------- | ----------------------------------------------------------------------------------- |
| `turn.started`      | `origin` (`user`, `scheduled`, `task_notification`)                                 |
| `user.message`      | `message`                                                                           |
| `text`              | `text`                                                                              |
| `thinking`          | `text`                                                                              |
| `tool.started`      | `tool_id`, `name`                                                                   |
| `tool.input`        | `tool_id`, `input_json`                                                             |
| `tool.result`       | `tool_id`, `text`, `is_error`, `truncated`                                          |
| `question.asked`    | `tool_use_id`, `questions` (at most 4)                                              |
| `question.answered` | `tool_use_id`, `question_index`, `answered_on` (`desktop`, `device`), `device_name` |
| `queue.changed`     | `queued` (`{"text"}` or `null`)                                                     |
| `session.changed`   | `session`                                                                           |
| `turn.error`        | `text`, `turn_ended`                                                                |
| `turn.ended`        | `model`                                                                             |

Example, taken from `frames-valid.json` (the inner frame of a sealed frame):

```json
{
  "kind": "question.answered",
  "tool_use_id": "toolu_07",
  "question_index": 0,
  "answered_on": "device",
  "device_name": "Pixel 9"
}
```

The first answer to a question wins; a second one gets the error `QUESTION_ALREADY_ANSWERED`. For `answered_on: "desktop"` the `device_name` is `null`.

## Errors

An `error` frame carries one code from a closed list. Codes go to logs; the client builds the text it shows.

| Code                                              | Meaning                                                                                   |
| ------------------------------------------------- | ----------------------------------------------------------------------------------------- |
| `BAD_FRAME`                                       | strict parsing, stage, direction, version or field limit violated; the connection closes  |
| `FRAME_TOO_LARGE`                                 | frame over the limit of its stage; the connection closes                                  |
| `BAD_TAG`                                         | wrong `seq` or a tag that does not verify; the connection closes                          |
| `UPDATE_SERVER`, `UPDATE_CLIENT`                  | no common protocol version; the named side must update                                    |
| `AUTH_FAILED`                                     | no pairing matches the proof (unknown, revoked or wrong proof, one code)                  |
| `PAIRING_UNAVAILABLE`                             | no pairing window, a wrong secret or too many attempts (one code)                         |
| `PAIRING_REJECTED`, `PAIRING_EXPIRED`             | the person rejected the device, or did not decide within the window                       |
| `PAIRING_LIMIT_REACHED`                           | the Desktop already holds 10 pairings                                                     |
| `PERMISSION_DENIED`                               | the request needs a higher device level                                                   |
| `PROJECT_NOT_FOUND`                               | the project does not exist or has remote access off (one code)                            |
| `TAB_NOT_FOUND`                                   | the tab does not exist or belongs to a hidden project                                     |
| `TAB_LIMIT_REACHED`                               | too many open tabs                                                                        |
| `NO_SESSION`                                      | the tab has no running session                                                            |
| `SESSION_BUSY`                                    | the turn runs or the session is busy                                                      |
| `QUESTION_NOT_FOUND`, `QUESTION_ALREADY_ANSWERED` | no open question, or it was answered                                                      |
| `INVALID_ARGUMENT`                                | a value that parses but the server refuses (for example an unknown model or effort level) |
| `INTERNAL`                                        | server error                                                                              |

A `bye` frame carries a `reason`: `shutdown`, `revoked`, `policy`, `update` or `auth_failed`.

## Versions and capabilities

The current version is 1 and there is no previous version. Each hello carries `protocol_min` and `protocol_max`, and its `v` equals the sender's `protocol_max`. After the hellos every frame has the negotiated version in `v`. The highest version both sides support is used. Without a common version the server sends a plain `error` with `UPDATE_CLIENT` (the client's maximum is lower) or `UPDATE_SERVER` and closes the connection.

An intermediary that changes `protocol_max` in a hello changes the bytes both transcripts hash, so the proofs fail.

`capabilities` is a list of strings in each hello. Version 1 defines none, and a receiver ignores a string it does not know. New optional behaviour is announced there; a new field in a body is a new protocol version.

## QR code

The QR code holds one JSON object as UTF-8 text, with every key present. `v` is the protocol version Desktop shows. Two kinds exist.

A `pair` code pairs a device:

```json
{
  "v": 1,
  "kind": "pair",
  "method": "qr",
  "pairing_id": "WlpaWlpaWlpaWlpaWlpaWg",
  "pair_secret": "gYKDhIWGh4iJiouMjY6PkJGSk5SVlpeYmZqbnJ2en6A",
  "desktop_pub": "BB8UAUa_sbJR-E9N2-DUzc_Xev2YSpUg41eUAh-DErue7JlaCLH6dwTfPcwLUKlmUmP7dxH5X5-KRJxQluR8iSs",
  "addrs": ["192.168.1.20"],
  "port": 49213,
  "name": "MacBook Kamila"
}
```

A `locate` code only gives the current addresses of the computer. It has no secret and no key, and it does not pair:

```json
{
  "v": 1,
  "kind": "locate",
  "method": null,
  "pairing_id": null,
  "pair_secret": null,
  "desktop_pub": null,
  "addrs": ["192.168.1.20", "fd00::20"],
  "port": 49213,
  "name": "MacBook Kamila"
}
```

A reader refuses a code in these cases: a `pair` code with `method`, `pairing_id`, `pair_secret` or `desktop_pub` set to `null`; a `locate` code with any of them set; no address or more than 8; an address that is not an IPv4 or IPv6 literal (a host name, or an address with a zone such as `fe80::1%en0`); port 0; an unknown, missing or repeated key. The `pair_secret` is a secret. Show it only in the code, and never write it to a log.

## Schema and fixtures

The files are in `crates/remote-protocol/`:

- `schema/remote-protocol-v1.schema.json`: JSON Schema (draft 2020-12). The root is `oneOf` the plain handshake frame and the sealed outer frame. `$defs` holds the inner frame and the QR payload, `x-frame-bodies` the body of every frame type and `x-event-kinds` the shape of every event kind. Every object has `additionalProperties: false` and lists all its keys in `required`.
- `fixtures/crypto-v1.json`: test-only keys (also as JWK), nonces and secrets of both sides, and the expected `Z`, `T_pair`, `K`, all proofs, the hello frames of one pairing and one authentication connection, `T_auth`, `Z_e`, both direction keys and sealed frames with their nonce, associated data, plaintext and ciphertext. A second pairing with other keys is included, for checking that the right pairing is picked among several.
- `fixtures/frames-valid.json`: one frame for each frame type and one `tab.event` for each event kind. Each entry has `name`, `direction`, `stage`, `frame` (the text on the wire), `inner` (the inner text or `null`), `key` (`k_c2s`, `k_s2c` or `null`), `seq`, `required_level` and `after` (the names of the entries a receiver takes first, because a handshake frame is only valid after the hello of its direction).
- `fixtures/frames-invalid.json`: frames a receiver must refuse, among them a `pair.request` and a `question.answered` whose device name has a Unicode format character. Each entry has `name`, `direction`, `stage`, `frames` (the sequence to feed), `key`, `expected_error` (a code from "Errors") and `pad_to_bytes` (when set, the frame is padded to that size).
- `fixtures/qr-v1.json`: the valid `pair` and `locate` texts and each refused text with its expected error.

An implementation in another language can run the cryptographic vector through its own library, every valid frame through its parser and every invalid frame to its expected code. The files are generated from the crate and tested against it; to regenerate them after a change to the types, run the `generated` test of `speedwave-remote-protocol` with `SPEEDWAVE_REGENERATE=1`.

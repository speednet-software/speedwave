import assert from "node:assert/strict";
import { test } from "node:test";
import { FrameReader, FrameWriter, type Direction } from "../src/sw/frames.ts";
import {
  ERROR_CODES,
  FRAME_TYPES,
  LOCAL_RANGE,
  macInput,
  negotiate,
  ProtocolError,
  TITLE_MAX_LENGTH,
  truncateTitle,
  type Envelope,
} from "../src/sw/protocol.ts";

const B32 = Buffer.alloc(32, 7).toString("base64url");
const B16 = Buffer.alloc(16, 3).toString("base64url");
const B65 = Buffer.concat([Buffer.from([4]), Buffer.alloc(64, 1)]).toString("base64url");
const LIMITS = { max_frame_to_extension: 524288, max_frame_to_desktop: 8388608 };

const BODIES: Record<string, unknown> = {
  "host.hello": { host_version: "0.1.0", origin: "chrome-extension://idfhaokoogcmdgjaippibfcflfaoafda/" },
  "desktop.hello": {
    protocol_min: 1,
    protocol_max: 1,
    desktop_version: "1.0.0",
    capabilities: ["future.thing"],
    desktop_nonce: B32,
    instance: "0123456789abcdef",
    limits: LIMITS,
  },
  "ext.hello": {
    protocol_min: 1,
    protocol_max: 1,
    ext_version: "0.1.0",
    channel: "dev",
    capabilities: [],
    ext_install_id: "3b241101-e2bb-4255-8caf-4136c566a962",
    pairing_id: null,
    browser: { brand: "Google Chrome", major: 159 },
    limits: LIMITS,
    policy: { managed: false },
    halted: false,
    lost_sessions: [],
  },
  "pair.request": { commitment: B32 },
  "pair.offer": { pairing_id: B16, desktop_pub: B65, pair_nonce: B32 },
  "pair.reveal": { ext_pub: B65, ext_nonce: B32, label: "Google Chrome 159" },
  "pair.done": { proof: B32 },
  "pair.revoke": { pairing_id: B16 },
  "auth.hello": { pairing_id: B16, ext_nonce: B32 },
  "auth.challenge": { proof: B32 },
  "auth.response": { proof: B32 },
  "auth.ok": {},
  "project.active": { project_label: "speedwave" },
  "session.request": { project_label: "speedwave" },
  "session.open": { project_label: "speedwave", level: "view" },
  "session.close": { reason: "closed" },
  "op.call": { op: "read_page", tab: "t1" },
  "op.result": { result: { tab: "t1", origin: "https://example.com", text: "Hello" }, error: null },
  event: { kind: "tab.added", tab: "t1", origin: "https://example.com", title: "Example", blocker: null },
  error: { code: "BAD_FRAME" },
  bye: { reason: "shutdown" },
};

function envelope(type: string, body: unknown, extra: Partial<Envelope> = {}): Record<string, unknown> {
  return { v: 1, type, id: "a1", re: null, seq: null, session: null, body: typeof body === "string" ? body : JSON.stringify(body), mac: null, ...extra };
}

const FROM_EXTENSION = new Set(["host.hello", "ext.hello", "pair.request", "pair.reveal", "auth.hello", "auth.response", "session.request", "op.result", "event"]);

function directionOf(type: unknown): Direction {
  return FROM_EXTENSION.has(String(type)) ? "extension_to_desktop" : "desktop_to_extension";
}

function decodeValue(frame: Record<string, unknown>) {
  return new FrameReader(directionOf(frame["type"])).readMessage(frame);
}

async function code(run: () => Promise<unknown>): Promise<string> {
  try {
    await run();
  } catch (error) {
    assert.ok(error instanceof ProtocolError, String(error));
    return error.code;
  }
  assert.fail("expected a ProtocolError");
}

test("every frame type has a valid sample that decodes from a parsed object", async () => {
  assert.deepEqual(Object.keys(BODIES).sort(), [...FRAME_TYPES].sort());
  for (const [type, body] of Object.entries(BODIES)) {
    const frame = envelope(type, body);
    assert.equal((await decodeValue(frame)).type, type);
  }
});

test("the envelope needs exactly the eight keys", async () => {
  const frame = envelope("auth.ok", {});
  assert.equal(await code(() => decodeValue({ ...frame, ts: 1 })), "BAD_FRAME");
  const { re: _re, ...missing } = frame;
  assert.equal(await code(() => decodeValue(missing)), "BAD_FRAME");
});

test("duplicate keys in the body are BAD_FRAME", async () => {
  const body = '{"code":"BAD_FRAME","code":"BAD_MAC"}';
  assert.equal(await code(() => decodeValue(envelope("error", body))), "BAD_FRAME");
});

test("unknown body keys, unknown types and bad values are BAD_FRAME", async () => {
  const cases: [string, unknown][] = [
    ["auth.ok", { extra: 1 }],
    ["error", { code: "NOT_A_CODE" }],
    ["op.call", { op: "click", tab: "t1" }],
    ["op.call", { op: "read_page" }],
    ["session.open", { project_label: "x", level: "act" }],
    ["pair.offer", { pairing_id: B16, desktop_pub: B32, pair_nonce: B32 }],
    ["auth.hello", { pairing_id: B16, ext_nonce: B32 + "=" }],
    ["event", { kind: "tab.removed", tab: "t1", origin: null, title: "x", blocker: null }],
    ["event", { kind: "page.secret", tab: null, origin: null, title: null, blocker: null }],
    ["event", { kind: "tab.paused", tab: "t1", origin: null, title: null }],
    ["event", { kind: "tab.paused", tab: "t1", origin: null, title: null, blocker: "nngceckbapebfimnlniiiahkandclblq" }],
    ["event", { kind: "tab.paused", tab: "t1", origin: null, title: null, blocker: "A".repeat(32) }],
    ["op.result", { result: null, error: null }],
    ["op.result", { result: { tabs: [] }, error: "INTERNAL" }],
    ["desktop.hello", { ...(BODIES["desktop.hello"] as object), instance: "XYZ" }],
    ["session.close", { reason: "user" }],
    ["event", { kind: "tab.added", tab: "t1", origin: "https://example.com/path", title: "x", blocker: null }],
    ["ext.hello", { ...(BODIES["ext.hello"] as object), browser: { brand: "<b>", major: 1 } }],
  ];
  for (const [type, body] of cases) {
    assert.equal(await code(() => decodeValue(envelope(type, body))), "BAD_FRAME", `${type} ${JSON.stringify(body)}`);
  }
  assert.equal(await code(() => decodeValue(envelope("op.prepare", {}))), "BAD_FRAME");
  assert.equal(await code(() => decodeValue(envelope("auth.ok", {}, { id: "bad id" }))), "BAD_FRAME");
  assert.equal(await code(() => decodeValue(envelope("auth.ok", "not json"))), "BAD_FRAME");
});

test("session.close with ended or tabs_closed travels from the extension and a pause names the blocking extension", async () => {
  for (const reason of ["ended", "tabs_closed"]) {
    const frame = envelope("session.close", { reason }, { session: "s1" });
    assert.equal((await new FrameReader("extension_to_desktop").readMessage(frame)).type, "session.close");
    assert.equal((await new FrameReader("desktop_to_extension").readMessage(frame)).type, "session.close");
  }
  const paused = { kind: "tab.paused", tab: "t1", origin: null, title: null, blocker: "nngceckbapebfimnlniiiahkandclblb" };
  assert.equal((await decodeValue(envelope("event", paused))).type, "event");
  for (const kind of ["tab.resumed", "resume", "stop"]) {
    assert.equal((await decodeValue(envelope("event", { kind, tab: null, origin: null, title: null, blocker: null }))).type, "event");
  }
});

test("an origin is at most 300 characters, as Desktop's Origin type requires", async () => {
  const at = (length: number) => `https://${"a".repeat(length - "https://".length)}`;
  const event = (origin: string) => envelope("event", { kind: "nav.navigated", tab: "t1", origin, title: null, blocker: null });
  assert.equal((await decodeValue(event(at(300)))).type, "event");
  assert.equal(await code(() => decodeValue(event(at(301)))), "BAD_FRAME");
});

test("a pair.reveal label over 64 characters or a host.hello origin over 256 is BAD_FRAME", async () => {
  const reveal = BODIES["pair.reveal"] as object;
  assert.equal((await decodeValue(envelope("pair.reveal", { ...reveal, label: "\u{1f600}".repeat(64) }))).type, "pair.reveal");
  assert.equal(await code(() => decodeValue(envelope("pair.reveal", { ...reveal, label: "x".repeat(65) }))), "BAD_FRAME");
  const host = BODIES["host.hello"] as object;
  assert.equal((await decodeValue(envelope("host.hello", { ...host, origin: "o".repeat(256) }))).type, "host.hello");
  assert.equal(await code(() => decodeValue(envelope("host.hello", { ...host, origin: "o".repeat(257) }))), "BAD_FRAME");
});

test("a list_tabs or tab.added title over 512 characters is BAD_FRAME, counted in code points", async () => {
  const listed = (title: string) =>
    envelope("op.result", { result: { tabs: [{ tab: "t1", title, origin: "https://example.com" }] }, error: null });
  const added = (title: string) =>
    envelope("event", { kind: "tab.added", tab: "t1", origin: "https://example.com", title, blocker: null });
  for (const frame of [listed, added]) {
    assert.equal((await decodeValue(frame("x".repeat(512)))).type, frame("").type);
    assert.equal((await decodeValue(frame("\u{1f600}".repeat(512)))).type, frame("").type);
    assert.equal(await code(() => decodeValue(frame("x".repeat(513)))), "BAD_FRAME");
    assert.equal(await code(() => decodeValue(frame("\u{1f600}".repeat(513)))), "BAD_FRAME");
  }
});

test("truncateTitle keeps at most 512 code points and never splits a surrogate pair", () => {
  assert.equal(TITLE_MAX_LENGTH, 512);
  assert.equal(truncateTitle(""), "");
  assert.equal(truncateTitle("x".repeat(512)), "x".repeat(512));
  assert.equal(truncateTitle("x".repeat(513)), "x".repeat(512));
  const emoji = "\u{1f600}";
  assert.equal(truncateTitle(emoji.repeat(300)), emoji.repeat(300));
  assert.equal(truncateTitle(emoji.repeat(513)), emoji.repeat(512));
  const shifted = truncateTitle("x" + emoji.repeat(512));
  assert.equal(shifted, "x" + emoji.repeat(511));
  assert.doesNotMatch(shifted, /[\uD800-\uDBFF](?![\uDC00-\uDFFF])|(?<![\uD800-\uDBFF])[\uDC00-\uDFFF]/);
  assert.equal([...truncateTitle("\u00e9".repeat(600))].length, 512);
});

test("truncateTitle replaces a lone surrogate with U+FFFD", () => {
  assert.equal(truncateTitle("a\ud800b"), "a\ufffdb");
  assert.equal(truncateTitle("a\udc00"), "a\ufffd");
  assert.equal(truncateTitle("\ud800".repeat(600)), "\ufffd".repeat(512));
  assert.equal(truncateTitle("\u{1f600}"), "\u{1f600}");
});

test("a non-integer number or a lone surrogate in a body is BAD_FRAME, as serde rejects them", async () => {
  const hello = JSON.stringify(BODIES["desktop.hello"]);
  for (const body of [hello.replace('"protocol_min":1', '"protocol_min":1.0'), hello.replace('"protocol_min":1', '"protocol_min":1e0')]) {
    assert.notEqual(body, hello);
    assert.equal(await code(() => decodeValue(envelope("desktop.hello", body))), "BAD_FRAME", body);
  }
  const label = '{"project_label":"\\ud800","level":"view"}';
  assert.equal(await code(() => decodeValue(envelope("session.open", label))), "BAD_FRAME");
});

test("unknown capability strings are accepted", async () => {
  const body = { ...(BODIES["desktop.hello"] as object), capabilities: ["chunk", "something.new"] };
  assert.equal((await decodeValue(envelope("desktop.hello", body))).type, "desktop.hello");
});

test("malformed seq or mac is BAD_MAC", async () => {
  assert.equal(await code(() => decodeValue(envelope("auth.ok", {}, { seq: -1 }))), "BAD_MAC");
  assert.equal(await code(() => decodeValue(envelope("auth.ok", {}, { seq: 1.5 }))), "BAD_MAC");
  assert.equal(await code(() => decodeValue(envelope("auth.ok", {}, { mac: "short" }))), "BAD_MAC");
});

test("a duplicate id is BAD_FRAME before authentication and accepted after it, as in Desktop", async () => {
  const reader = new FrameReader("desktop_to_extension");
  await reader.readMessage(envelope("error", { code: "INTERNAL" }, { id: "d1" }));
  assert.equal(await code(() => reader.readMessage(envelope("error", { code: "INTERNAL" }, { id: "d1" }))), "BAD_FRAME");

  const key = await crypto.subtle.generateKey({ name: "HMAC", hash: "SHA-256" }, false, ["sign", "verify"]);
  const authed = new FrameReader("desktop_to_extension");
  await authed.readMessage(envelope("error", { code: "INTERNAL" }, { id: "d1" }));
  authed.authenticate(key);
  const writer = new FrameWriter("desktop_to_extension");
  writer.authenticate(key);
  for (const id of ["d1", "d2", "d2"]) {
    const frame = await authed.readMessage(await writer.write("session.close", { reason: "closed" }, { id, v: 1 }));
    assert.equal(frame.envelope.id, id);
  }
});

test("frames over the limit are FRAME_TOO_LARGE", async () => {
  const big = envelope("error", { code: "INTERNAL" });
  big["body"] = JSON.stringify({ code: "INTERNAL" }) + " ".repeat(512 * 1024);
  assert.equal(await code(() => decodeValue(big)), "FRAME_TOO_LARGE");
});

test("an authenticated reader rejects a bad MAC at the expected seq and a skipped seq with a valid MAC, each for its own reason", async () => {
  const key = await crypto.subtle.generateKey({ name: "HMAC", hash: "SHA-256" }, false, ["sign", "verify"]);
  const writer = new FrameWriter("desktop_to_extension");
  writer.authenticate(key);
  const first = await writer.write("session.close", { reason: "closed" }, { id: "d1", v: 1 });
  const second = await writer.write("session.close", { reason: "closed" }, { id: "d2", v: 1 });
  const reader = (): FrameReader => {
    const r = new FrameReader("desktop_to_extension");
    r.authenticate(key);
    return r;
  };
  assert.notEqual(first.mac, "A".repeat(43));
  await assert.rejects(reader().readMessage({ ...first, mac: "A".repeat(43) }), /BAD_MAC: MAC mismatch/);
  await assert.rejects(reader().readMessage(second), /BAD_MAC: unexpected seq/);
  assert.equal((await reader().readMessage(first)).envelope.id, "d1");
});

test("mac_input is the label followed by length-prefixed fields", () => {
  const env: Envelope = { v: 1, type: "op.call", id: "a1", re: null, seq: 4, session: "s1", body: "{}", mac: null };
  const part = (s: string) => {
    const b = Buffer.from(s, "utf8");
    const h = Buffer.alloc(4);
    h.writeUInt32BE(b.length);
    return Buffer.concat([h, b]);
  };
  const expected = Buffer.concat([
    Buffer.from("speedwave-browser-frame-v1"),
    part("1"),
    part("op.call"),
    part("a1"),
    part(""),
    part("4"),
    part("s1"),
    part("{}"),
  ]);
  assert.deepEqual(Buffer.from(macInput(env)), expected);
});

test("version negotiation picks the highest common version and names the side to update", () => {
  assert.deepEqual(LOCAL_RANGE, { min: 1, max: 1 });
  assert.deepEqual(negotiate({ min: 1, max: 1 }, { min: 1, max: 1 }), { ok: true, version: 1 });
  assert.deepEqual(negotiate({ min: 1, max: 2 }, { min: 1, max: 1 }), { ok: true, version: 1 });
  assert.deepEqual(negotiate({ min: 2, max: 3 }, { min: 1, max: 2 }), { ok: true, version: 2 });
  assert.deepEqual(negotiate({ min: 1, max: 1 }, { min: 2, max: 3 }), { ok: false, update: "UPDATE_EXTENSION" });
  assert.deepEqual(negotiate({ min: 3, max: 4 }, { min: 1, max: 2 }), { ok: false, update: "UPDATE_DESKTOP" });
});

test("error codes are unique", () => {
  assert.equal(new Set(ERROR_CODES).size, ERROR_CODES.length);
});

test("the session error code is SESSION_BUSY; SESSION_LIMIT is gone", async () => {
  assert.ok((ERROR_CODES as readonly string[]).includes("SESSION_BUSY"));
  assert.ok(!(ERROR_CODES as readonly string[]).includes("SESSION_LIMIT"));
  assert.equal((await decodeValue(envelope("error", { code: "SESSION_BUSY" }))).type, "error");
  assert.equal(await code(() => decodeValue(envelope("error", { code: "SESSION_LIMIT" }))), "BAD_FRAME");
});

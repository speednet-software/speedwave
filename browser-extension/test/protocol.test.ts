import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { FrameReader, FrameWriter, type Direction } from "../src/sw/frames.ts";
import {
  ERROR_CODES,
  MAX_ACTION_TEXT_CHARS,
  MAX_TARGET_NAME_CHARS,
  MAX_HOST_PATH_CHARS,
  MAX_PREPARE_TTL_MS,
  MAX_OPTIONS,
  MAX_UPLOAD_BYTES,
  SESSION_FRAME_TYPES,
  type FrameType,
  MAX_WAIT_MS,
  FRAME_TYPES,
  isPageUrl,
  isSite,
  LOCAL_RANGE,
  macInput,
  MAX_PAGE_TEXT_CHARS,
  MAX_PAGE_URL_CHARS,
  MAX_SESSION_SENSITIVE_PAGES,
  MAX_SITE_RULES,
  MAX_SKIPPED_FRAMES,
  MAX_FRAME_ORIGINS,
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
  "session.open": { project_label: "speedwave", level: "view", sites: { mode: "list", rules: [] }, consent: "ask" },
  "session.policy": { level: "browse", sites: { mode: "ask", rules: ["https://example.com", "*.example.org"] }, consent: "relaxed" },
  "session.pages": { sensitive_pages: ["gitlab.example.com/-/user_settings/*", "*.bank.example"], show_actions: true },
  "session.stop": {},
  "site.request": { origin: "http://homeassistant.local:8123" },
  "session.close": { reason: "closed" },
  "op.call": { op: "read_page", tab: "t1", cursor: null, link: null, url: null, direction: null },
  "op.result": {
    result: { tab: "t1", origin: "https://example.com", text: "Hello", cursor: null, skipped_frames: [] },
    error: null,
  },
  "op.prepare": { prepare_id: "p1", tab: "t1", action: { hover: { element: "e9" } }, ttl_ms: 1000 },
  "op.prepared": { prepare_id: "p1", report: null, error: "STALE_REF" },
  "op.commit": { prepare_id: "p1", action_digest: B32 },
  "op.cancel": { prepare_id: "p1" },
  "consent.request": { consent_id: "k1", prepare_id: "p1", action_digest: B32, task_allowed: false },
  "consent.answer": { consent_id: "k1", action_digest: B32, answer: "deny" },
  event: { kind: "tab.added", tab: "t1", origin: "https://example.com", title: "Example", blocker: null },
  error: { code: "BAD_FRAME" },
  bye: { reason: "shutdown" },
};

function envelope(type: string, body: unknown, extra: Partial<Envelope> = {}): Record<string, unknown> {
  const session = SESSION_FRAME_TYPES.has(type as FrameType) ? "s1" : null;
  return { v: 1, type, id: "a1", re: null, seq: null, session, body: typeof body === "string" ? body : JSON.stringify(body), mac: null, ...extra };
}

const FROM_EXTENSION = new Set([
  "host.hello",
  "ext.hello",
  "pair.request",
  "pair.reveal",
  "auth.hello",
  "auth.response",
  "session.request",
  "op.result",
  "op.prepared",
  "consent.answer",
  "event",
]);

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
    ["op.call", { op: "click", tab: "t1", cursor: null, link: null, url: null, direction: null }],
    ["op.call", { op: "read_page", cursor: null, link: null, url: null, direction: null }],
    ["op.call", { op: "read_page", tab: "t1", cursor: null }],
    ["session.open", { project_label: "x", level: "admin", sites: { mode: "list", rules: [] } }],
    ["session.open", { project_label: "x", level: "view" }],
    ["session.policy", { level: "browse", sites: { mode: "always", rules: [] }, consent: "ask" }],
    ["session.policy", { level: "browse", sites: { mode: "list", rules: [] }, consent: "careful" }],
    ["session.policy", { level: "browse", sites: { mode: "list", rules: [] } }],
    ["event", { kind: "site.approved", tab: "t1", origin: "https://example.com", title: null, blocker: null }],
    ["event", { kind: "site.approved", tab: null, origin: null, title: null, blocker: null }],
    ["event", { kind: "nav.navigated", tab: null, origin: "https://example.com", title: null, blocker: null }],
    ["event", { kind: "nav.navigated", tab: "t1", origin: null, title: null, blocker: null }],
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
  const label = '{"project_label":"\\ud800","level":"view","sites":{"mode":"list","rules":[]}}';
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

const PAGE = { tab: "t1", origin: "https://example.com", text: "x", cursor: null, skipped_frames: [] };
const SHOT = { tab: "t1", origin: "https://example.com", image: "_9j_4AAQ", width: 8, height: 8, masked: 0 };

async function opResultCode(result: unknown): Promise<string | null> {
  try {
    await decodeValue(envelope("op.result", { result, error: null }));
    return null;
  } catch (error) {
    assert.ok(error instanceof ProtocolError, String(error));
    return error.code;
  }
}

const NO_ARGS = { tab: null, cursor: null, link: null, url: null, direction: null };

test("op.call carries exactly the arguments its op takes", async () => {
  const ok: unknown[] = [
    { ...NO_ARGS, op: "list_tabs" },
    { ...NO_ARGS, op: "read_page", tab: "t1" },
    { ...NO_ARGS, op: "read_page", tab: "t1", cursor: 0xffffffff },
    { ...NO_ARGS, op: "screenshot", tab: "t1" },
    { ...NO_ARGS, op: "navigate", tab: "t1", link: "e12" },
    { ...NO_ARGS, op: "navigate", tab: "t1", url: "https://example.com/" },
    { ...NO_ARGS, op: "navigate", tab: "t1", url: "http://example.com/ścieżka?a=b#c" },
    { ...NO_ARGS, op: "open_tab", tab: "t1", link: "e9999999999999999" },
    { ...NO_ARGS, op: "close_tab", tab: "t1" },
    { ...NO_ARGS, op: "scroll", tab: "t1", direction: "up" },
    { ...NO_ARGS, op: "scroll", tab: "t1", direction: "down" },
  ];
  for (const body of ok) {
    assert.equal((await decodeValue(envelope("op.call", body))).type, "op.call", JSON.stringify(body));
  }
  const bad: unknown[] = [
    { ...NO_ARGS, op: "list_tabs", cursor: 0 },
    { ...NO_ARGS, op: "list_tabs", tab: "t1" },
    { ...NO_ARGS, op: "read_page" },
    { ...NO_ARGS, op: "read_page", tab: "t1", cursor: -1 },
    { ...NO_ARGS, op: "read_page", tab: "t1", cursor: 0x100000000 },
    { ...NO_ARGS, op: "read_page", tab: "t1", cursor: 1.5 },
    { ...NO_ARGS, op: "read_page", tab: "t1", link: "e1" },
    { ...NO_ARGS, op: "screenshot", tab: "t1", cursor: 0 },
    { ...NO_ARGS, op: "screenshot" },
    { ...NO_ARGS, op: "navigate", tab: "t1" },
    { ...NO_ARGS, op: "navigate", tab: "t1", link: "e1", url: "https://example.com/" },
    { ...NO_ARGS, op: "navigate", link: "e1" },
    { ...NO_ARGS, op: "open_tab", tab: "t1", url: "https://example.com/" },
    { ...NO_ARGS, op: "close_tab", tab: "t1", direction: "up" },
    { ...NO_ARGS, op: "scroll", tab: "t1" },
    { ...NO_ARGS, op: "scroll", tab: "t1", direction: "left" },
    { ...NO_ARGS, op: "navigate", tab: "t1", link: "e0" },
    { ...NO_ARGS, op: "navigate", tab: "t1", link: "#e12" },
    { ...NO_ARGS, op: "navigate", tab: "t1", link: "f1e2" },
    { ...NO_ARGS, op: "navigate", tab: "t1", link: "e12345678901234567" },
    { ...NO_ARGS, op: "navigate", tab: "t1", url: "javascript:alert(1)" },
    { ...NO_ARGS, op: "navigate", tab: "t1", url: "HTTPS://example.com" },
    { ...NO_ARGS, op: "navigate", tab: "t1", url: "https://" },
    { ...NO_ARGS, op: "navigate", tab: "t1", url: "https://example.com/a b" },
    { ...NO_ARGS, op: "navigate", tab: "t1", url: "https://example.com/\n" },
    { ...NO_ARGS, op: "navigate", tab: "t1", url: "https://example.com/\u007f" },
    { ...NO_ARGS, op: "navigate", tab: "t1", url: `https://example.com/${"a".repeat(MAX_PAGE_URL_CHARS)}` },
  ];
  for (const body of bad) {
    assert.equal(await code(() => decodeValue(envelope("op.call", body))), "BAD_FRAME", JSON.stringify(body));
  }
  const longest = `https://example.com/${"ż".repeat(MAX_PAGE_URL_CHARS - 20)}`;
  assert.ok(isPageUrl(longest));
  assert.ok(!isPageUrl(`${longest}a`));
});

test("a site is an exact origin without the default port or a wildcard over two labels, never an IP", () => {
  for (const site of [
    "https://example.com",
    "http://example.com",
    "https://sub.example.com:8443",
    "http://localhost:3000",
    "https://xn--bcher-kva.example",
    "*.example.com",
    "*.co.uk",
    "https://a-b.example",
    "http://example.com:443",
    "https://example.com:80",
  ]) {
    assert.ok(isSite(site), site);
  }
  for (const site of [
    "",
    "*",
    "*.",
    "*.com",
    "example.com",
    "ftp://example.com",
    "https://",
    "https://Example.com",
    "https://example.com/",
    "https://example.com?q=1",
    "https://user@example.com",
    "https://example.com:0",
    "https://example.com:08080",
    "https://example.com:65536",
    "https://example.com:",
    "https://example.com:443",
    "http://example.com:80",
    "https://example..com",
    "https://example.com.",
    "https://-example.com",
    "https://exa_mple.com",
    "https://127.0.0.1",
    "http://192.168.1.10:8080",
    "*.10.0.0.1",
    "https://[::1]",
    "*.*.example.com",
    "https://żółw.example",
    "https://*.example.com",
    `https://${"a".repeat(64)}.example`,
  ]) {
    assert.ok(!isSite(site), site);
  }
  assert.ok(isSite(`https://${"a".repeat(63)}.example`));
});

test("a tab result carries a tab and an origin, a closed tab result only the tab", async () => {
  assert.equal(await opResultCode({ tab: "t1", origin: "https://example.com" }), null);
  assert.equal(await opResultCode({ tab: "t1" }), null);
  assert.equal(await opResultCode({ tab: "t1", origin: "https://example.com/x" }), "BAD_FRAME");
  assert.equal(await opResultCode({ tab: "t1", origin: "https://example.com", extra: 1 }), "BAD_FRAME");
  assert.equal(await opResultCode({}), "BAD_FRAME");
});

test("a sites policy has at most 100 rules", async () => {
  const rules = (n: number) => Array.from({ length: n }, (_, i) => `https://s${i}.example`);
  const policy = (n: number) => envelope("session.policy", { level: "browse", sites: { mode: "list", rules: rules(n) }, consent: "ask" });
  assert.equal((await decodeValue(policy(MAX_SITE_RULES))).type, "session.policy");
  assert.equal(await code(() => decodeValue(policy(MAX_SITE_RULES + 1))), "BAD_FRAME");
});

test("session.pages takes at most 200 host and path patterns, as SensitivePage and PagePattern define them", async () => {
  const pages = (patterns: string[]) => envelope("session.pages", { sensitive_pages: patterns, show_actions: true });
  const many = (n: number) => Array.from({ length: n }, (_, i) => `s${i}.example/admin/*`);
  assert.equal((await decodeValue(pages(many(MAX_SESSION_SENSITIVE_PAGES)))).type, "session.pages");
  assert.equal(await code(() => decodeValue(pages(many(MAX_SESSION_SENSITIVE_PAGES + 1)))), "BAD_FRAME");
  for (const good of ["localhost/admin", "*.example", "a.example/%C5%82*", "a.example/*/settings/*.json", `a.example/${"x".repeat(502)}`]) {
    assert.equal((await decodeValue(pages([good]))).type, "session.pages", good);
  }
  for (const bad of [
    "",
    "/admin",
    "https://a.example/admin",
    "a.example:8443/admin",
    "A.example/admin",
    "a.example/admin?tab=1",
    "a.example/admin#x",
    "a.example/ad min",
    "a.example/\u017c",
    "*.*.example",
    "10.0.0.1/admin",
    "a_b.example",
    `a.example/${"x".repeat(503)}`,
  ]) {
    assert.equal(await code(() => decodeValue(pages([bad]))), "BAD_FRAME", bad);
  }
  assert.equal(await code(() => decodeValue(envelope("session.pages", { sensitive_pages: ["a.example"], show_actions: true }, { session: null }))), "BAD_FRAME");
});

test("a read_page result has at most 48 000 code points of text and 64 skipped frames", async () => {
  assert.equal(await opResultCode({ ...PAGE, text: "\u{1f600}".repeat(MAX_PAGE_TEXT_CHARS) }), null);
  assert.equal(await opResultCode({ ...PAGE, text: "x".repeat(MAX_PAGE_TEXT_CHARS + 1) }), "BAD_FRAME");
  const frame = { origin: null, reason: "unavailable" };
  assert.equal(await opResultCode({ ...PAGE, skipped_frames: Array(MAX_SKIPPED_FRAMES).fill(frame) }), null);
  assert.equal(await opResultCode({ ...PAGE, skipped_frames: Array(MAX_SKIPPED_FRAMES + 1).fill(frame) }), "BAD_FRAME");
  assert.equal(await opResultCode({ ...PAGE, cursor: 48_000 }), null);
  assert.equal(await opResultCode({ ...PAGE, skipped_frames: [{ origin: "https://a.example", reason: "ad" }] }), null);
  assert.equal(await opResultCode({ ...PAGE, skipped_frames: [{ origin: null, reason: "hidden" }] }), "BAD_FRAME");
  assert.equal(await opResultCode({ ...PAGE, skipped_frames: [{ origin: "data:", reason: "ad" }] }), "BAD_FRAME");
  assert.equal(await opResultCode({ ...PAGE, skipped_frames: [{ reason: "ad" }] }), "BAD_FRAME");
  const { cursor: _cursor, ...noCursor } = PAGE;
  assert.equal(await opResultCode(noCursor), "BAD_FRAME");
});

test("a read_page result may carry up to 64 frame origins, and session.pages carries the show-actions switch", async () => {
  const origins = (n: number) => Array.from({ length: n }, (_, i) => `https://f${i}.example`);
  assert.equal(await opResultCode({ ...PAGE, frame_origins: origins(MAX_FRAME_ORIGINS) }), null);
  assert.equal(await opResultCode({ ...PAGE, frame_origins: [] }), null);
  assert.equal(await opResultCode({ ...PAGE, frame_origins: origins(MAX_FRAME_ORIGINS + 1) }), "BAD_FRAME");
  assert.equal(await opResultCode({ ...PAGE, frame_origins: ["https://a.example/path"] }), "BAD_FRAME");
  assert.equal(await opResultCode({ ...PAGE, frame_origins: null }), "BAD_FRAME");
  assert.equal(await code(() => decodeValue(envelope("session.pages", { sensitive_pages: [] }))), "BAD_FRAME");
  assert.equal(await code(() => decodeValue(envelope("session.pages", { sensitive_pages: [], show_actions: "yes" }))), "BAD_FRAME");
});

test("a screenshot result carries a base64url JPEG and unsigned sizes", async () => {
  assert.equal(await opResultCode(SHOT), null);
  assert.equal(await opResultCode({ ...SHOT, image: "_9j_" }), null);
  for (const image of ["", "_9j", "/9j/4AAQ", "_9j_4AAQ==", "iVBORw0KGgo", "_9j_4A.Q"]) {
    assert.equal(await opResultCode({ ...SHOT, image }), "BAD_FRAME", image);
  }
  assert.equal(await opResultCode({ ...SHOT, width: -1 }), "BAD_FRAME");
  assert.equal(await opResultCode({ ...SHOT, masked: 0x100000000 }), "BAD_FRAME");
  assert.equal(await opResultCode({ ...SHOT, text: "x" }), "BAD_FRAME");
  assert.equal(await opResultCode({ ...PAGE, image: "_9j_" }), "BAD_FRAME");
});

test("the new error codes follow NO_PROJECT in the schema's order", () => {
  const schema = JSON.parse(
    readFileSync(new URL("../../crates/browser-protocol/schema/browser-protocol-v1.schema.json", import.meta.url), "utf8"),
  ) as { $defs: { ErrorCode: { enum: string[] } } };
  const codes = schema.$defs.ErrorCode.enum;
  const tail = codes.slice(codes.indexOf("NO_PROJECT"));
  assert.deepEqual(tail.slice(1).sort(), [
    "ACTION_FAILED",
    "ACT_DISABLED",
    "AUDIT_UNAVAILABLE",
    "BLOCKED_BY_OTHER_EXTENSION",
    "BROWSE_DISABLED",
    "INVALID_ARGUMENT",
    "PROJECT_NOT_ACTIVE",
    "SCREENSHOT_BLOCKED_BY_BROWSER_POLICY",
    "SCREENSHOT_BLOCKED_BY_PII_POLICY",
    "SCREENSHOT_DISABLED",
    "SCREENSHOT_OUTDATED",
    "TAB_NOT_OPENED_BY_AGENT",
    "URL_NOT_FROM_PAGE",
  ]);
  assert.deepEqual(ERROR_CODES.slice(ERROR_CODES.indexOf("NO_PROJECT")), tail);
});

const PREPARE = { prepare_id: "p1", tab: "t1", ttl_ms: 1000 };

async function prepareCode(action: unknown): Promise<string | null> {
  try {
    await decodeValue(envelope("op.prepare", { ...PREPARE, action }));
    return null;
  } catch (error) {
    assert.ok(error instanceof ProtocolError, String(error));
    return error.code;
  }
}

test("op.prepare carries exactly one known action with its own arguments", async () => {
  for (const action of [
    { click: { element: "e1", button: "right", click_count: 2 } },
    { type: { element: "e1", text: "ż".repeat(MAX_ACTION_TEXT_CHARS), replace: false } },
    { type: { element: "e1", text: "", replace: true } },
    { select: { element: "e1", values: [""] } },
    { press_key: { key: "Escape", element: null } },
    { press_key: { key: "Backspace", element: "e42" } },
    { wait: { ms: null, text: null, navigation: true } },
    { dialog_respond: { accept: true, prompt_text: "" } },
    { upload: { element: "e1", files: [{ path: "C:\\a\\b.pdf", bytes: 0 }] } },
    { upload: { element: "e1", files: [{ path: "d:/a/..b/c..", bytes: MAX_UPLOAD_BYTES }] } },
    { upload: { element: "e1", files: [{ path: "C:\\a", bytes: 1 }, { path: "/b", bytes: MAX_UPLOAD_BYTES - 1 }] } },
    { navigate: { url: null, link: null, history: "reload" } },
    { close_tab: {} },
  ]) {
    assert.equal(await prepareCode(action), null, JSON.stringify(action));
  }
  for (const action of [
    { type: { element: "e1", text: "ż".repeat(MAX_ACTION_TEXT_CHARS + 1), replace: true } },
    { type: { element: "e1", text: "", replace: false } },
    { type: { element: "e1", text: "x" } },
    { type: { element: "e1", text: "x", replace: "yes" } },
    { press_key: { key: "Tab", element: null } },
    { press_key: { key: "a", element: null } },
    { press_key: { key: "Control+a", element: null } },
    { press_key: { key: "Meta+c", element: null } },
    { press_key: { key: "Escape" } },
    { press_key: { key: "Escape", element: "#e1" } },
    { click: { element: "e1", button: "left", click_count: 0 } },
    { hover: { element: "e1" }, close_tab: {} },
    {},
    "close_tab",
    { evaluate: {} },
    { wait: { ms: 1, text: "x", navigation: null } },
    { wait: { ms: null, text: null, navigation: null } },
    { wait: { ms: MAX_WAIT_MS + 1, text: null, navigation: null } },
    { dialog_respond: { accept: false, prompt_text: "x" } },
    { upload: { element: "e1", files: [] } },
    { upload: { element: "e1", files: [{ path: "/a\u0085b", bytes: 1 }] } },
    { upload: { element: "e1", files: [{ path: "x".repeat(MAX_HOST_PATH_CHARS + 1), bytes: 1 }] } },
    { upload: { element: "e1", files: [{ path: "docs/raport.pdf", bytes: 1 }] } },
    { upload: { element: "e1", files: [{ path: "../poza.txt", bytes: 1 }] } },
    { upload: { element: "e1", files: [{ path: "/Users/a/p/../../b/.ssh/id_rsa", bytes: 1 }] } },
    { upload: { element: "e1", files: [{ path: "C:\\a\\..\\b", bytes: 1 }] } },
    { upload: { element: "e1", files: [{ path: "C:raport.pdf", bytes: 1 }] } },
    { upload: { element: "e1", files: [{ path: "\\\\wsl.localhost\\Ubuntu\\a", bytes: 1 }] } },
    { upload: { element: "e1", files: [{ path: "\\\\?\\C:\\a", bytes: 1 }] } },
    { upload: { element: "e1", files: [{ path: "/a", bytes: MAX_UPLOAD_BYTES + 1 }] } },
    { upload: { element: "e1", files: [{ path: "/a", bytes: 1 }, { path: "/b", bytes: MAX_UPLOAD_BYTES }] } },
    { upload: { element: "e1", files: [{ path: "/a", bytes: 2 ** 53 }] } },
    { navigate: { url: "https://example.com/", link: "e1", history: null } },
    { select: { element: "e1", values: Array<string>(MAX_OPTIONS + 1).fill("x") } },
  ]) {
    assert.equal(await prepareCode(action), "BAD_FRAME", JSON.stringify(action).slice(0, 80));
  }
  for (const ttl_ms of [0, MAX_PREPARE_TTL_MS + 1]) {
    const frame = envelope("op.prepare", { ...PREPARE, ttl_ms, action: { close_tab: {} } });
    assert.equal(await code(() => decodeValue(frame)), "BAD_FRAME", String(ttl_ms));
  }
});

test("every act frame names its session and no stage one frame has to", async () => {
  const cancel = envelope("op.cancel", { prepare_id: "p1" });
  await decodeValue(cancel);
  assert.equal(await code(() => decodeValue({ ...cancel, session: null })), "BAD_FRAME");
  await decodeValue(envelope("session.close", { reason: "closed" }));
});

test("an action or wait result reads as its own shape and an event about a consent or an action names only its tab", async () => {
  const action = {
    tab: "t1",
    origin: "https://example.com",
    effect: "dialog",
    selected: null,
    dialog: "prompt",
    target: null,
    length_before: null,
    length_after: null,
  };
  for (const result of [
    action,
    { ...action, selected: ["a"], dialog: null },
    { ...action, target: { role: "textbox", name: "Notatki" } },
    { ...action, length_before: 0, length_after: 4 },
    { tab: "t1", met: false },
  ]) {
    await decodeValue(envelope("op.result", { result, error: null }));
  }
  for (const result of [
    { ...action, effect: "downloaded" },
    { ...action, met: true },
    { tab: "t1", met: 1 },
    { ...action, target: { role: "text box", name: "" } },
    { ...action, target: { role: "textbox", name: "x".repeat(MAX_TARGET_NAME_CHARS + 1) } },
    { ...action, length_before: -1 },
  ]) {
    assert.equal(await code(() => decodeValue(envelope("op.result", { result, error: null }))), "BAD_FRAME");
  }
  for (const kind of ["consent.pending", "action.started"]) {
    const event = { kind, tab: "t1", origin: null, title: null, blocker: null };
    await decodeValue(envelope("event", event));
    for (const refused of [
      { ...event, tab: null },
      { ...event, title: "x" },
      { ...event, origin: "https://example.com" },
      { ...event, blocker: "nngceckbapebfimnlniiiahkandclblb" },
    ]) {
      assert.equal(await code(() => decodeValue(envelope("event", refused))), "BAD_FRAME", JSON.stringify(refused));
    }
  }
});

import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";
import { base64urlDecode, base64urlEncode } from "../src/sw/bytes.ts";
import {
  authTranscriptHash,
  commitment,
  derivePairingKey,
  deriveDirectionKeys,
  ecdhSharedSecret,
  exportRawPublicKey,
  hmac,
  importRawPublicKey,
  LABEL_AUTH_DESKTOP,
  LABEL_AUTH_EXTENSION,
  LABEL_PAIR_DONE,
  pairingCode,
  pairTranscriptHash,
  verifyFrameMac,
} from "../src/sw/crypto.ts";
import { FrameReader, FrameWriter, type Direction } from "../src/sw/frames.ts";
import {
  ACTION_EFFECTS,
  ACTION_KINDS,
  ACTIONS,
  BROWSER_BRAND_PATTERN,
  CHORDS,
  CONSENT_ANSWERS,
  CONTROL_STATES,
  MAX_CONTROL_STATES,
  DIALOG_KINDS,
  HISTORY_STEPS,
  KEYS,
  MAX_ACTION_TEXT_CHARS,
  MAX_CHORD_REPEAT,
  MAX_HOST_PATH_CHARS,
  MAX_PREPARE_TTL_MS,
  MAX_OPTION_CHARS,
  MAX_TARGET_NAME_CHARS,
  MAX_OPTIONS,
  MAX_UPLOAD_BYTES,
  MAX_WAIT_TEXT_CHARS,
  MAX_UPLOAD_FILES,
  MAX_WAIT_MS,
  MODIFIERS,
  MOUSE_BUTTONS,
  parseBody,
  USER_STEPS,
  BYE_REASONS,
  CHANNELS,
  ERROR_CODES,
  EVENT_KINDS,
  EXTENSION_ID_PATTERN,
  FRAME_TYPES,
  HOST_ORIGIN_MAX_LENGTH,
  LABEL_MAX_LENGTH,
  AX_ROLE_PATTERN,
  JPEG_IMAGE_PATTERN,
  LEVELS,
  isSite,
  LINK_REF_PATTERN,
  macInput,
  MAX_PAGE_TEXT_CHARS,
  MAX_PAGE_URL_CHARS,
  MAX_PAGE_PATTERN_CHARS,
  MAX_SESSION_SENSITIVE_PAGES,
  MAX_SITE_RULES,
  MAX_SKIPPED_FRAMES,
  MAX_FRAME_ORIGINS,
  OPS,
  ORIGIN_MAX_LENGTH,
  ORIGIN_PATTERN,
  parseEnvelope,
  ProtocolError,
  SCROLL_DIRECTIONS,
  SESSION_CLOSE_REASONS,
  SITES_MODES,
  CONSENT_MODES,
  SKIP_REASONS,
  TITLE_MAX_LENGTH,
  type ActionKind,
  type AnyFrame,
  type UserStep,
} from "../src/sw/protocol.ts";
import { actionDigest } from "../src/sw/action-digest.ts";
import { isFieldStep } from "../src/sw/classify.ts";
import { allows, denied } from "../src/sw/sites.ts";
import { sameHmacKey } from "./support/keys.ts";
import { ROOT } from "./support/source.ts";

const PROTOCOL_DIR = join(ROOT, "..", "crates", "browser-protocol");
const readPaths = new Set<string>();

function readJson<T>(path: string): T {
  readPaths.add(path);
  return JSON.parse(readFileSync(join(PROTOCOL_DIR, path), "utf8")) as T;
}

interface Jwk {
  crv: string;
  d: string;
  kty: string;
  x: string;
  y: string;
}

interface CryptoVector {
  [key: string]: unknown;
  ext_key: { jwk: Jwk; public: string; scalar: string };
  desktop_key: { jwk: Jwk; public: string; scalar: string };
  mac_frame: { frame: string; key: string };
}

interface ValidCase {
  direction: Direction;
  frame: string;
  key: string | null;
  name: string;
}

interface InvalidCase {
  direction: Direction;
  expected_error: string;
  frames: string[];
  key: string | null;
  name: string;
  pad_to_bytes: number | null;
}

interface SitesFixture {
  denylist: string[];
  cases: { rules: string[]; origin: string; allowed: boolean }[];
}

interface DigestFixture {
  session: string;
  basis: string;
  cases: { name: string; body: string; action_digest: string }[];
}

interface FieldStepFixture {
  cases: { kind: ActionKind; user_step: UserStep | null; field_step: boolean }[];
}

const sites = readJson<SitesFixture>("fixtures/sites-v1.json");
const fieldSteps = readJson<FieldStepFixture>("fixtures/field-steps-v1.json");
const digests = readJson<DigestFixture>("fixtures/action-digest-v1.json");
const vector = readJson<CryptoVector>("fixtures/crypto-v1.json");
const validCases = readJson<ValidCase[]>("fixtures/frames-valid.json");
const invalidCases = readJson<InvalidCase[]>("fixtures/frames-invalid.json");
interface SchemaProperty {
  maxLength?: number;
  maxItems?: number;
  minimum?: number;
  maximum?: number;
  items?: { maxLength?: number };
}

interface SchemaDef {
  required?: string[];
  enum?: string[];
  pattern?: string;
  maxLength?: number;
  properties?: Record<string, SchemaProperty>;
  oneOf?: { required: string[] }[];
}

const schema = readJson<{ $defs: Record<string, SchemaDef> }>(
  "schema/browser-protocol-v1.schema.json",
);

function text(name: string): string {
  const value = vector[name];
  assert.equal(typeof value, "string", name);
  return value as string;
}

function bytes(name: string): Uint8Array {
  const decoded = base64urlDecode(text(name));
  assert.ok(decoded !== null, name);
  return decoded;
}

async function hmacKey(name: string): Promise<CryptoKey> {
  return crypto.subtle.importKey("raw", Buffer.from(bytes(name)), { name: "HMAC", hash: "SHA-256" }, false, [
    "sign",
    "verify",
  ]);
}

async function importPrivate(jwk: Jwk): Promise<CryptoKey> {
  return crypto.subtle.importKey("jwk", { ...jwk, ext: false }, { name: "ECDH", namedCurve: "P-256" }, false, [
    "deriveBits",
  ]);
}

test("the test reads every fixture and schema file of crates/browser-protocol", () => {
  const present = ["schema", "fixtures"].flatMap((dir) => readdirSync(join(PROTOCOL_DIR, dir)).map((f) => `${dir}/${f}`));
  assert.deepEqual(present.sort(), [...readPaths].sort());
});

test("closed lists and patterns match the protocol schema", () => {
  const defs = schema.$defs;
  assert.deepEqual([...FRAME_TYPES], defs["FrameType"]?.enum);
  assert.deepEqual([...ERROR_CODES], defs["ErrorCode"]?.enum);
  assert.deepEqual([...EVENT_KINDS], defs["EventKind"]?.enum);
  assert.deepEqual([...CHANNELS], defs["Channel"]?.enum);
  assert.deepEqual([...BYE_REASONS], defs["ByeReason"]?.enum);
  assert.deepEqual([...OPS], defs["Op"]?.enum);
  assert.deepEqual([...LEVELS], defs["Level"]?.enum);
  assert.deepEqual([...SESSION_CLOSE_REASONS], defs["SessionCloseReason"]?.enum);
  assert.deepEqual([...SKIP_REASONS], defs["SkipReason"]?.enum);
  assert.deepEqual([...SITES_MODES], defs["SitesMode"]?.enum);
  assert.deepEqual([...CONSENT_MODES], defs["ConsentMode"]?.enum);
  assert.deepEqual([...SCROLL_DIRECTIONS], defs["ScrollDirection"]?.enum);
  assert.deepEqual([...ACTIONS], defs["ActionArgs"]?.oneOf?.map((variant) => variant.required[0]));
  assert.deepEqual([...ACTION_KINDS], defs["ActionKind"]?.enum);
  assert.deepEqual([...USER_STEPS], defs["UserStep"]?.enum);
  assert.deepEqual([...CONSENT_ANSWERS], defs["ConsentAnswer"]?.enum);
  assert.deepEqual([...MOUSE_BUTTONS], defs["MouseButton"]?.enum);
  assert.deepEqual([...KEYS], defs["Key"]?.enum);
  assert.deepEqual([...CHORDS], defs["Chord"]?.enum);
  assert.deepEqual([...MODIFIERS], defs["Modifier"]?.enum);
  assert.deepEqual([...HISTORY_STEPS], defs["HistoryStep"]?.enum);
  assert.deepEqual([...ACTION_EFFECTS], defs["ActionEffect"]?.enum);
  assert.deepEqual([...DIALOG_KINDS], defs["DialogKind"]?.enum);
  assert.deepEqual([...CONTROL_STATES], defs["ControlState"]?.enum);
  assert.equal(LINK_REF_PATTERN.source, new RegExp(defs["LinkRef"]?.pattern ?? "").source);
  assert.equal(JPEG_IMAGE_PATTERN.source, new RegExp(defs["JpegImage"]?.pattern ?? "").source);
  assert.equal(AX_ROLE_PATTERN.source, new RegExp(defs["AxRole"]?.pattern ?? "").source);
  assert.equal(ORIGIN_PATTERN.source, new RegExp(defs["Origin"]?.pattern ?? "").source);
  assert.equal(BROWSER_BRAND_PATTERN.source, new RegExp(defs["BrowserBrand"]?.pattern ?? "").source);
  assert.equal(EXTENSION_ID_PATTERN.source, new RegExp(defs["ExtensionId"]?.pattern ?? "").source);
});

test("length limits match the protocol schema", () => {
  const defs = schema.$defs;
  assert.equal(ORIGIN_MAX_LENGTH, defs["Origin"]?.maxLength);
  assert.equal(HOST_ORIGIN_MAX_LENGTH, defs["HostHelloBody"]?.properties?.["origin"]?.maxLength);
  assert.equal(LABEL_MAX_LENGTH, defs["PairRevealBody"]?.properties?.["label"]?.maxLength);
  assert.equal(TITLE_MAX_LENGTH, defs["TabInfo"]?.properties?.["title"]?.maxLength);
  assert.equal(TITLE_MAX_LENGTH, defs["EventBody"]?.properties?.["title"]?.maxLength);
  assert.equal(MAX_PAGE_TEXT_CHARS, defs["ReadPageOutput"]?.properties?.["text"]?.maxLength);
  assert.equal(MAX_SKIPPED_FRAMES, defs["ReadPageOutput"]?.properties?.["skipped_frames"]?.maxItems);
  assert.equal(MAX_FRAME_ORIGINS, defs["ReadPageOutput"]?.properties?.["frame_origins"]?.maxItems);
  assert.equal(MAX_PAGE_URL_CHARS, defs["PageUrl"]?.maxLength);
  assert.equal(MAX_SITE_RULES, defs["SitesPolicy"]?.properties?.["rules"]?.maxItems);
  assert.equal(MAX_SESSION_SENSITIVE_PAGES, defs["SessionPagesBody"]?.properties?.["sensitive_pages"]?.maxItems);
  assert.equal(MAX_PAGE_PATTERN_CHARS, defs["PagePattern"]?.maxLength);
  assert.equal(MAX_PREPARE_TTL_MS, defs["OpPrepareBody"]?.properties?.["ttl_ms"]?.maximum);
  assert.equal(2, defs["ClickArgs"]?.properties?.["click_count"]?.maximum);
  assert.equal(MAX_ACTION_TEXT_CHARS, defs["TypeArgs"]?.properties?.["text"]?.maxLength);
  assert.equal(MAX_ACTION_TEXT_CHARS, defs["DialogRespondArgs"]?.properties?.["prompt_text"]?.maxLength);
  assert.equal(MAX_OPTIONS, defs["SelectArgs"]?.properties?.["values"]?.maxItems);
  assert.equal(MAX_OPTION_CHARS, defs["SelectArgs"]?.properties?.["values"]?.items?.maxLength);
  assert.equal(MAX_WAIT_TEXT_CHARS, defs["WaitArgs"]?.properties?.["text"]?.maxLength);
  assert.equal(MAX_UPLOAD_BYTES, defs["UploadFile"]?.properties?.["bytes"]?.maximum);
  assert.equal(MAX_OPTION_CHARS, defs["ActionOutput"]?.properties?.["selected"]?.items?.maxLength);
  assert.equal(MAX_WAIT_MS, defs["WaitArgs"]?.properties?.["ms"]?.maximum);
  assert.equal(MAX_UPLOAD_FILES, defs["UploadArgs"]?.properties?.["files"]?.maxItems);
  assert.equal(MAX_HOST_PATH_CHARS, defs["UploadFile"]?.properties?.["path"]?.maxLength);
  assert.equal(MAX_OPTIONS, defs["ActionOutput"]?.properties?.["selected"]?.maxItems);
  assert.equal(MAX_TARGET_NAME_CHARS, defs["KeyTarget"]?.properties?.["name"]?.maxLength);
  assert.equal(MAX_TARGET_NAME_CHARS, defs["PreparedReport"]?.properties?.["step_field"]?.maxLength);
  assert.equal(MAX_CONTROL_STATES, defs["ControlChange"]?.properties?.["before"]?.maxItems);
  assert.equal(MAX_CONTROL_STATES, defs["ControlChange"]?.properties?.["after"]?.maxItems);
  assert.equal(MAX_CHORD_REPEAT, defs["PressChordArgs"]?.properties?.["repeat"]?.maximum);
  assert.equal(MAX_ACTION_TEXT_CHARS, defs["TypeFocusArgs"]?.properties?.["text"]?.maxLength);
  assert.equal(MAX_FRAME_ORIGINS, defs["ScreenshotOutput"]?.properties?.["frame_origins"]?.maxItems);
  assert.equal(MAX_SITE_RULES, defs["SessionPagesBody"]?.properties?.["work_from_screenshots"]?.maxItems);
});

test("the action digest of every case of the protocol digest fixture reproduces", async () => {
  const basis = base64urlDecode(digests.basis);
  assert.ok(basis !== null);
  assert.deepEqual(
    digests.cases.map((c) => Object.keys(JSON.parse(c.body).action)[0]).filter((a, i, all) => all.indexOf(a) === i),
    [...ACTIONS],
  );
  for (const c of digests.cases) {
    const body = parseBody("op.prepare", c.body);
    assert.equal(base64urlEncode(await actionDigest(digests.session, body, basis)), c.action_digest, c.name);
  }
  const unique = new Set(digests.cases.map((c) => c.action_digest));
  assert.equal(unique.size, digests.cases.length);
});

test("the extension takes a step for the person's own field exactly where Desktop does", () => {
  assert.equal(fieldSteps.cases.length, ACTION_KINDS.length * (USER_STEPS.length + 1));
  for (const c of fieldSteps.cases) {
    assert.equal(isFieldStep({ kind: c.kind, userStep: c.user_step }), c.field_step, `${c.kind} ${String(c.user_step)}`);
  }
});

test("the prepared report and the commit of the valid fixtures carry the digest of the prepared typing", async () => {
  const frame = (name: string) => JSON.parse(JSON.parse(validCases.find((c) => c.name === name)?.frame ?? "{}").body);
  const typing = digests.cases.find((c) => c.name === "type")?.action_digest;
  assert.ok(typing !== undefined);
  assert.equal(frame("op.prepared").report.action_digest, typing);
  assert.equal(frame("op.commit").action_digest, typing);
  assert.equal(frame("consent.answer").action_digest, typing);
});

test("site matching follows every case of the protocol sites fixture", () => {
  assert.ok(sites.cases.length >= 20);
  for (const c of sites.cases) {
    for (const rule of c.rules) {
      assert.ok(isSite(rule), rule);
    }
    for (const mode of SITES_MODES) {
      assert.equal(allows({ mode, rules: c.rules }, c.origin), c.allowed, `${c.origin} under ${c.rules.join(", ")}`);
    }
  }
});

test("every host of the protocol denylist is denied whatever the scheme or port, and its neighbours are not", () => {
  assert.ok(sites.denylist.length > 20);
  for (const entry of sites.denylist) {
    const host = entry.replace(/^\*\./, "");
    for (const origin of [`https://${host}`, `http://${host}:8080`]) {
      assert.ok(denied(origin), origin);
      assert.ok(!allows({ mode: "list", rules: [origin.startsWith("https") ? origin : "*.never.example"] }, origin), origin);
    }
    assert.equal(denied(`https://sub.${host}`), sites.denylist.includes(`*.${host}`), entry);
    assert.ok(!denied(`https://not${host}`), entry);
  }
  assert.ok(!denied("http://[::1]:3000"));
});

async function reader(direction: Direction, key: string | null): Promise<FrameReader> {
  const r = new FrameReader(direction);
  if (key !== null) {
    r.authenticate(await hmacKey(key));
  }
  return r;
}

const TEXT_ONLY_CASES = ["duplicate envelope key", "frame over the limit"];

test("every valid fixture frame is accepted as the parsed message Chrome delivers and rebuilt byte for byte", async () => {
  const types = new Set<string>();
  for (const c of validCases) {
    const frame: AnyFrame = await (await reader(c.direction, c.key)).readMessage(JSON.parse(c.frame));
    types.add(frame.type);
    const writer = new FrameWriter(c.direction);
    if (c.key !== null) {
      writer.authenticate(await hmacKey(c.key));
    }
    const rebuilt = await writer.write(frame.type, frame.body, {
      id: frame.envelope.id,
      re: frame.envelope.re,
      session: frame.envelope.session,
      v: frame.envelope.v,
    });
    assert.equal(JSON.stringify(rebuilt), c.frame, c.name);
  }
  assert.deepEqual([...types].sort(), [...FRAME_TYPES].sort());
});

test("only the fixture cases about the frame text cannot reach the extension as a parsed message", () => {
  const textOnly = invalidCases.filter((c) => c.pad_to_bytes !== null || c.name === "duplicate envelope key");
  assert.deepEqual([...new Set(textOnly.map((c) => c.name))].sort(), TEXT_ONLY_CASES);
});

test("every invalid fixture frame fails with its code as the parsed message Chrome delivers", async () => {
  for (const c of invalidCases.filter((c) => !TEXT_ONLY_CASES.includes(c.name))) {
    const frames = [...c.frames];
    const r = await reader(c.direction, c.key);
    const last = frames.pop() ?? "";
    for (const setup of frames) {
      await r.readMessage(JSON.parse(setup));
    }
    let code: string | null = null;
    try {
      await r.readMessage(JSON.parse(last));
    } catch (error) {
      assert.ok(error instanceof ProtocolError, `${c.name}: ${String(error)}`);
      code = error.code;
    }
    assert.equal(code, c.expected_error, c.name);
  }
});

test("the crypto vector reproduces through the extension's WebCrypto code", async () => {
  const extPrivate = await importPrivate(vector.ext_key.jwk);
  const desktopPrivate = await importPrivate(vector.desktop_key.jwk);
  const extPublic = base64urlDecode(vector.ext_key.public);
  const desktopPublic = base64urlDecode(vector.desktop_key.public);
  assert.ok(extPublic !== null && desktopPublic !== null);
  assert.equal(vector.ext_key.jwk.d, vector.ext_key.scalar);
  assert.equal(
    base64urlEncode(await exportRawPublicKey(await importRawPublicKey(extPublic))),
    vector.ext_key.public,
  );

  assert.equal(base64urlEncode(await commitment(extPublic, bytes("ext_nonce"))), text("commitment"));

  const z = await ecdhSharedSecret(extPrivate, await importRawPublicKey(desktopPublic));
  assert.equal(base64urlEncode(z), text("z"));
  const zDesktop = await ecdhSharedSecret(desktopPrivate, await importRawPublicKey(extPublic));
  assert.equal(base64urlEncode(zDesktop), text("z"));

  const tPair = await pairTranscriptHash({
    pairingId: text("pairing_id"),
    extInstallId: text("ext_install_id"),
    origin: text("origin"),
    desktopNonce: text("desktop_nonce"),
    extPub: vector.ext_key.public,
    extNonce: text("ext_nonce"),
    desktopPub: vector.desktop_key.public,
    pairNonce: text("pair_nonce"),
  });
  assert.equal(base64urlEncode(tPair), text("t_pair"));

  const k = await derivePairingKey(z, tPair);
  assert.equal(k.extractable, false);
  assert.ok(await sameHmacKey(k, Buffer.from(bytes("k"))));
  assert.equal(await pairingCode(tPair), text("code"));
  assert.equal(base64urlEncode(await hmac(k, LABEL_PAIR_DONE, tPair)), text("pair_done_proof"));

  const hello = (name: string) => parseEnvelope(JSON.parse(text(name)));
  const desktopHello = hello("desktop_hello_frame");
  const extHello = hello("ext_hello_frame");
  const authHello = hello("auth_hello_frame");
  assert.equal(base64urlEncode(macInput(desktopHello)), text("desktop_hello_mac_input"));
  assert.equal(base64urlEncode(macInput(extHello)), text("ext_hello_mac_input"));
  assert.equal(base64urlEncode(macInput(authHello)), text("auth_hello_mac_input"));
  assert.equal(JSON.parse(authHello.body).ext_nonce, text("auth_ext_nonce"));

  const tAuth = await authTranscriptHash(desktopHello, extHello, authHello);
  assert.equal(base64urlEncode(tAuth), text("t_auth"));
  assert.equal(base64urlEncode(await hmac(k, LABEL_AUTH_DESKTOP, tAuth)), text("desktop_auth_proof"));
  assert.equal(base64urlEncode(await hmac(k, LABEL_AUTH_EXTENSION, tAuth)), text("extension_auth_proof"));

  const keys = await deriveDirectionKeys(k, tAuth);
  assert.ok(await sameHmacKey(keys.desktopToExtension, Buffer.from(bytes("k_d2e"))));
  assert.ok(await sameHmacKey(keys.extensionToDesktop, Buffer.from(bytes("k_e2d"))));
  assert.equal(vector.mac_frame.key, "k_d2e");
  const macFrame = parseEnvelope(JSON.parse(vector.mac_frame.frame));
  assert.ok(await verifyFrameMac(keys.desktopToExtension, macFrame));
  assert.ok(!(await verifyFrameMac(keys.extensionToDesktop, macFrame)));
});


test("every read_page result among the valid fixtures carries every key the schema requires, a stage 1 one without frame_origins included", () => {
  const required = schema.$defs["ReadPageOutput"]?.required ?? [];
  assert.ok(!required.includes("frame_origins"));
  const reads = validCases
    .map((c) => JSON.parse(c.frame) as { type: string; body: string })
    .filter((f) => f.type === "op.result")
    .map((f) => (JSON.parse(f.body) as { result: Record<string, unknown> | null }).result)
    .filter((r): r is Record<string, unknown> => r !== null && "text" in r);
  assert.ok(reads.some((r) => !("frame_origins" in r)));
  assert.ok(reads.some((r) => "frame_origins" in r));
  for (const read of reads) {
    assert.deepEqual(required.filter((key) => !(key in read)), []);
  }
});

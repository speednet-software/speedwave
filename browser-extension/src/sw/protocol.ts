import { base64urlDecode, concatBytes, lp, utf8, utf8Length } from "./bytes.ts";
import { JsonError, parseStrictJson, type JsonObject, type JsonValue } from "./json.ts";
import { charCount } from "../shared/chars.ts";

export const PROTOCOL_CURRENT = 1;
export const PROTOCOL_PREVIOUS: number | null = null;
export const NATIVE_HOST_NAME = "dev.speedwave.browser";
export const MAX_FRAME_TO_EXTENSION = 512 * 1024;
export const MAX_FRAME_TO_DESKTOP = 8 * 1024 * 1024;
export const PAIRING_WINDOW_SECS = 120;
export const FRAME_MAC_LABEL = "speedwave-browser-frame-v1";

export const FRAME_TYPES = [
  "host.hello",
  "desktop.hello",
  "ext.hello",
  "pair.request",
  "pair.offer",
  "pair.reveal",
  "pair.done",
  "pair.revoke",
  "auth.hello",
  "auth.challenge",
  "auth.response",
  "auth.ok",
  "project.active",
  "session.request",
  "session.open",
  "session.policy",
  "session.pages",
  "session.stop",
  "session.close",
  "op.call",
  "op.result",
  "op.prepare",
  "op.prepared",
  "op.commit",
  "op.cancel",
  "consent.request",
  "consent.answer",
  "site.request",
  "event",
  "error",
  "bye",
] as const;
export type FrameType = (typeof FRAME_TYPES)[number];
export const SESSION_FRAME_TYPES: ReadonlySet<FrameType> = new Set<FrameType>([
  "session.pages",
  "session.stop",
  "op.prepare",
  "op.prepared",
  "op.commit",
  "op.cancel",
  "consent.request",
  "consent.answer",
  "site.request",
]);

export const EVENT_KINDS = [
  "tab.offered",
  "tab.added",
  "tab.removed",
  "nav.navigated",
  "nav.blocked",
  "scope.request",
  "download.blocked",
  "dialog.opened",
  "stop",
  "debugger.detached",
  "rule.denied",
  "human.takeover",
  "policy.changed",
  "update.pending",
  "tab.paused",
  "tab.resumed",
  "resume",
  "site.approved",
  "site.denied",
  "consent.pending",
  "action.started",
  "screenshots.request",
] as const;
export type EventKind = (typeof EVENT_KINDS)[number];

export const ERROR_CODES = [
  "BAD_FRAME",
  "UNKNOWN_TYPE",
  "UNKNOWN_OP",
  "UNSUPPORTED_VERSION",
  "FRAME_TOO_LARGE",
  "CHUNK_ERROR",
  "DUPLICATE_ID",
  "NOT_PAIRED",
  "AUTH_FAILED",
  "HALTED",
  "NO_SESSION",
  "SESSION_BUSY",
  "DISABLED_BY_POLICY",
  "INSTANCE_NOT_ALLOWED",
  "UPDATE_DESKTOP",
  "UPDATE_EXTENSION",
  "TAB_NOT_IN_SESSION",
  "OUT_OF_SCOPE",
  "FRAME_OUT_OF_SCOPE",
  "NAV_BLOCKED",
  "ACTION_BLOCKED_BY_POLICY",
  "USER_STEP",
  "NOT_PREPARED",
  "PREPARE_EXPIRED",
  "TARGET_CHANGED",
  "TARGET_OBSCURED",
  "INPUT_UNCONFIRMED",
  "STALE_REF",
  "NOT_ACTIONABLE",
  "USER_DENIED",
  "CANCELLED",
  "TIMEOUT",
  "TAB_UNAVAILABLE",
  "TAB_NOT_VISIBLE",
  "DIALOG_OPEN",
  "CAPTURE_FAILED",
  "REDACTION_FAILED",
  "INTERNAL",
  "BROWSER_NOT_PAIRED",
  "BROWSER_NOT_CONNECTED",
  "PAIRING_REVOKED",
  "ORIGIN_FORBIDDEN",
  "INTEGRATION_DISABLED",
  "DISABLED_BY_ORGANIZATION",
  "READ_ONLY",
  "ORIGIN_DENIED_FIXED",
  "ORIGIN_NOT_ALLOWED",
  "CONSENT_PENDING",
  "CONSENT_DENIED",
  "CONSENT_EXPIRED",
  "HUMAN_TAKEOVER_REQUIRED",
  "STOPPED_BY_USER",
  "DEBUGGER_DETACHED",
  "TARGET_NOT_FOUND",
  "NAVIGATION_FAILED",
  "PAIRING_NOT_STARTED",
  "BAD_MAC",
  "NO_PROJECT",
  "SCREENSHOT_DISABLED",
  "SCREENSHOT_BLOCKED_BY_PII_POLICY",
  "INVALID_ARGUMENT",
  "BLOCKED_BY_OTHER_EXTENSION",
  "AUDIT_UNAVAILABLE",
  "PROJECT_NOT_ACTIVE",
  "URL_NOT_FROM_PAGE",
  "BROWSE_DISABLED",
  "TAB_NOT_OPENED_BY_AGENT",
  "ACT_DISABLED",
  "ACTION_FAILED",
  "SCREENSHOT_OUTDATED",
  "SCREENSHOT_BLOCKED_BY_BROWSER_POLICY",
] as const;
export type ErrorCode = (typeof ERROR_CODES)[number];

export const CHANNELS = ["dev", "beta", "store"] as const;
export type Channel = (typeof CHANNELS)[number];
export const BYE_REASONS = ["update", "policy", "auth_failed", "shutdown", "revoked"] as const;
export type ByeReason = (typeof BYE_REASONS)[number];
export const OPS = ["list_tabs", "read_page", "screenshot", "navigate", "open_tab", "close_tab", "scroll"] as const;
export type Op = (typeof OPS)[number];
export const LEVELS = ["view", "browse", "act"] as const;
export type Level = (typeof LEVELS)[number];
export const SITES_MODES = ["list", "ask"] as const;
export type SitesMode = (typeof SITES_MODES)[number];
export const CONSENT_MODES = ["ask", "relaxed"] as const;
export type ConsentMode = (typeof CONSENT_MODES)[number];
export const SCROLL_DIRECTIONS = ["up", "down"] as const;
export type ScrollDirection = (typeof SCROLL_DIRECTIONS)[number];
export const SESSION_CLOSE_REASONS = [
  "closed",
  "project_changed",
  "integration_disabled",
  "shutdown",
  "ended",
  "tabs_closed",
] as const;
export type SessionCloseReason = (typeof SESSION_CLOSE_REASONS)[number];
export const SKIP_REASONS = ["origin_not_allowed", "ad", "unavailable"] as const;
export type SkipReason = (typeof SKIP_REASONS)[number];
export const ACTIONS = [
  "click",
  "type",
  "select",
  "press_key",
  "hover",
  "wait",
  "dialog_respond",
  "upload",
  "navigate",
  "close_tab",
  "click_point",
  "type_focus",
  "press_chord",
] as const;
export type Action = (typeof ACTIONS)[number];
const SCREEN_ACTIONS = ["click_point", "type_focus", "press_chord"] as const satisfies readonly Action[];
export const ACTION_KINDS = ["read", "interact", "navigate", "input", "submit", "delete", "upload"] as const;
export type ActionKind = (typeof ACTION_KINDS)[number];
export const USER_STEPS = [
  "password",
  "one_time_code",
  "payment",
  "captcha",
  "grant",
  "show_password",
  "credential_page",
  "sensitive_page",
] as const;
export type UserStep = (typeof USER_STEPS)[number];
export const CONSENT_ANSWERS = ["deny", "once", "task"] as const;
export type ConsentAnswer = (typeof CONSENT_ANSWERS)[number];
export const MOUSE_BUTTONS = ["left", "right"] as const;
export type MouseButton = (typeof MOUSE_BUTTONS)[number];
export const KEYS = [
  "ArrowUp",
  "ArrowDown",
  "ArrowLeft",
  "ArrowRight",
  "Escape",
  "PageUp",
  "PageDown",
  "Home",
  "End",
  "Enter",
  "Backspace",
  "Delete",
] as const;
export type Key = (typeof KEYS)[number];
export const CHORDS = [
  "Tab",
  "Shift+Tab",
  "Shift+Enter",
  "Ctrl+Home",
  "Ctrl+End",
  "Ctrl+ArrowUp",
  "Ctrl+ArrowDown",
  "Ctrl+ArrowLeft",
  "Ctrl+ArrowRight",
  "Shift+ArrowUp",
  "Shift+ArrowDown",
  "Shift+ArrowLeft",
  "Shift+ArrowRight",
  "Ctrl+Shift+ArrowUp",
  "Ctrl+Shift+ArrowDown",
  "Ctrl+Shift+ArrowLeft",
  "Ctrl+Shift+ArrowRight",
  "Ctrl+A",
  "F2",
  "Ctrl+Z",
  "Ctrl+Y",
  "Ctrl+B",
  "Ctrl+I",
  "Ctrl+U",
  "Ctrl+Shift+5",
] as const;
export type Chord = (typeof CHORDS)[number];
export const MODIFIERS = ["shift"] as const;
export type Modifier = (typeof MODIFIERS)[number];
export const HISTORY_STEPS = ["back", "forward", "reload"] as const;
export type HistoryStep = (typeof HISTORY_STEPS)[number];
export const ACTION_EFFECTS = ["none", "navigated", "new_tab", "dialog"] as const;
export type ActionEffect = (typeof ACTION_EFFECTS)[number];
export const DIALOG_KINDS = ["alert", "confirm", "prompt", "beforeunload"] as const;
export const CONTROL_STATES = ["checked", "unchecked", "mixed", "expanded", "collapsed"] as const;
export type ControlState = (typeof CONTROL_STATES)[number];
export const MAX_CONTROL_STATES = 2;
export type DialogKind = (typeof DIALOG_KINDS)[number];
export const MAX_PAGE_TEXT_CHARS = 48_000;
export const MAX_SKIPPED_FRAMES = 64;
export const MAX_FRAME_ORIGINS = 64;
export const MAX_SITE_RULES = 100;
export const MAX_SESSION_SENSITIVE_PAGES = 200;
export const MAX_PAGE_PATTERN_CHARS = 512;
export const MAX_PAGE_URL_CHARS = 2048;
export const CAPABILITY_LEVEL_BROWSE = "level.browse";
export const CAPABILITY_LEVEL_ACT = "level.act";
export const CAPABILITY_ACT_SCREENSHOTS = "act.screenshots";
export const MAX_PREPARE_TTL_MS = 600_000;
export const MAX_ACTION_TEXT_CHARS = 65_536;
export const MAX_OPTION_CHARS = 512;
export const MAX_TARGET_NAME_CHARS = 512;
export const MAX_OPTIONS = 100;
export const MAX_WAIT_TEXT_CHARS = 512;
export const MAX_WAIT_MS = 60_000;
export const MAX_UPLOAD_FILES = 10;
export const MAX_UPLOAD_BYTES = 10 * 1024 * 1024;
export const MAX_HOST_PATH_CHARS = 4096;
export const MAX_CHORD_REPEAT = 100;
const SCREEN_AXIS_MAX = 0xffff;
export const JPEG_IMAGE_PATTERN = /^_9j_[A-Za-z0-9_-]*$/;

export interface Envelope {
  v: number;
  type: FrameType;
  id: string;
  re: string | null;
  seq: number | null;
  session: string | null;
  body: string;
  mac: string | null;
}

export interface Limits {
  max_frame_to_extension: number;
  max_frame_to_desktop: number;
}

export interface TabInfo {
  tab: string;
  title: string;
  origin: string;
}

export interface ListTabsResult {
  tabs: TabInfo[];
}

export interface SkippedFrame {
  origin: string | null;
  reason: SkipReason;
}

export interface ReadPageResult {
  tab: string;
  origin: string;
  text: string;
  cursor: number | null;
  skipped_frames: SkippedFrame[];
  frame_origins?: string[];
}

export interface ScreenshotResult {
  tab: string;
  origin: string;
  image: string;
  width: number;
  height: number;
  masked: number;
  frame_origins?: string[];
}

export interface TabResult {
  tab: string;
  origin: string;
}

export interface ClosedTabResult {
  tab: string;
}

export interface KeyTarget {
  role: string;
  name: string;
}

interface ActionResult {
  tab: string;
  origin: string;
  effect: ActionEffect;
  selected: string[] | null;
  dialog: DialogKind | null;
  target: KeyTarget | null;
  length_before: number | null;
  length_after: number | null;
  frame_origin?: string;
  control?: ControlChange;
}

export interface ControlChange {
  before: ControlState[];
  after: ControlState[] | null;
}

interface WaitResult {
  tab: string;
  met: boolean;
}

export type OpOutput =
  | ListTabsResult
  | ReadPageResult
  | ScreenshotResult
  | TabResult
  | ClosedTabResult
  | ActionResult
  | WaitResult;

export interface UploadFile {
  path: string;
  bytes: number;
}

export type ScreenPoint = [number, number];
export type ScreenRegion = [number, number, number, number];

export type ActionArgs =
  | { click: { element: string; button: MouseButton; click_count: number } }
  | { type: { element: string; text: string; replace: boolean } }
  | { select: { element: string; values: string[] } }
  | { press_key: { key: Key; element: string | null } }
  | { hover: { element: string } }
  | { wait: { ms: number | null; text: string | null; navigation: boolean | null } }
  | { dialog_respond: { accept: boolean; prompt_text: string | null } }
  | { upload: { element: string; files: UploadFile[] } }
  | { navigate: { url: string | null; link: string | null; history: HistoryStep | null } }
  | { close_tab: Record<string, never> }
  | { click_point: { coordinate: ScreenPoint; click_count: number; modifiers: Modifier[] } }
  | { type_focus: { text: string } }
  | { press_chord: { key: Chord; repeat: number } };

export function worksFromScreenshot(action: ActionArgs): boolean {
  return SCREEN_ACTIONS.some((name) => name in action);
}

interface PreparedReport {
  kind: ActionKind;
  user_step: UserStep | null;
  top_origin: string;
  frame_origin: string;
  destination_origin: string | null;
  basis_digest: string;
  action_digest: string;
  step_field?: string;
}

export interface SitesPolicy {
  mode: SitesMode;
  rules: string[];
}

export interface Bodies {
  "host.hello": { host_version: string; origin: string };
  "desktop.hello": {
    protocol_min: number;
    protocol_max: number;
    desktop_version: string;
    capabilities: string[];
    desktop_nonce: string;
    instance: string;
    limits: Limits;
  };
  "ext.hello": {
    protocol_min: number;
    protocol_max: number;
    ext_version: string;
    channel: Channel;
    capabilities: string[];
    ext_install_id: string;
    pairing_id: string | null;
    browser: { brand: string; major: number };
    limits: Limits;
    policy: { managed: boolean };
    halted: boolean;
    lost_sessions: string[];
  };
  "pair.request": { commitment: string };
  "pair.offer": { pairing_id: string; desktop_pub: string; pair_nonce: string };
  "pair.reveal": { ext_pub: string; ext_nonce: string; label: string };
  "pair.done": { proof: string };
  "pair.revoke": { pairing_id: string };
  "auth.hello": { pairing_id: string; ext_nonce: string };
  "auth.challenge": { proof: string };
  "auth.response": { proof: string };
  "auth.ok": Record<string, never>;
  "project.active": { project_label: string | null };
  "session.request": { project_label: string };
  "session.open": { project_label: string; level: Level; sites: SitesPolicy; consent: ConsentMode };
  "session.policy": { level: Level; sites: SitesPolicy; consent: ConsentMode };
  "session.pages": { sensitive_pages: string[]; show_actions: boolean; work_from_screenshots?: string[] };
  "session.stop": Record<string, never>;
  "site.request": { origin: string };
  "session.close": { reason: SessionCloseReason };
  "op.call": {
    op: Op;
    tab: string | null;
    cursor: number | null;
    link: string | null;
    url: string | null;
    direction: ScrollDirection | null;
    new_site?: boolean;
    coordinate?: ScreenPoint;
    region?: ScreenRegion;
  };
  "op.result": { result: OpOutput | null; error: ErrorCode | null };
  "op.prepare": { prepare_id: string; tab: string; action: ActionArgs; ttl_ms: number };
  "op.prepared": { prepare_id: string; report: PreparedReport | null; error: ErrorCode | null };
  "op.commit": { prepare_id: string; action_digest: string };
  "op.cancel": { prepare_id: string };
  "consent.request": { consent_id: string; prepare_id: string; action_digest: string; task_allowed: boolean };
  "consent.answer": { consent_id: string; action_digest: string; answer: ConsentAnswer };
  event: { kind: EventKind; tab: string | null; origin: string | null; title: string | null; blocker: string | null };
  error: { code: ErrorCode };
  bye: { reason: ByeReason };
}

export type OpResult = Bodies["op.result"];

export function failure(error: ErrorCode): OpResult {
  return { result: null, error };
}

export function isJpeg(bytes: Uint8Array): boolean {
  return bytes[0] === 0xff && bytes[1] === 0xd8 && bytes[2] === 0xff;
}

export type AnyFrame = { [T in FrameType]: { type: T; envelope: Envelope; body: Bodies[T] } }[FrameType];

export class ProtocolError extends Error {
  readonly code: ErrorCode;

  constructor(code: ErrorCode, detail: string) {
    super(`${code}: ${detail}`);
    this.code = code;
  }
}

function badFrame(detail: string): never {
  throw new ProtocolError("BAD_FRAME", detail);
}

type Check = (value: JsonValue | undefined, path: string) => void;

function isObject(value: JsonValue | undefined): value is JsonObject {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

const ID_PATTERN = /^[A-Za-z0-9_-]{1,64}$/;
export const LINK_REF_PATTERN = /^e[1-9][0-9]{0,15}$/;
export const AX_ROLE_PATTERN = /^[A-Za-z]{1,64}$/;
const PAGE_URL_FORBIDDEN = /[\x00-\x20\x7f]/;
const CONTROL_CHARACTER = /[\u0000-\u001f\u007f-\u009f]/;
const ABSOLUTE_PATH = /^(\/(?![\\/])|[A-Za-z]:[\\/])/;
const SITE_PORT = /^[1-9][0-9]{0,4}$/;
const PAGE_PATTERN_PATH = /^[!-"$->@-~]*$/;
const HOST_LABEL = /^(?!-)[a-z0-9-]{1,63}(?<!-)$/;
const MAX_HOST_LENGTH = 253;
export const ORIGIN_PATTERN = /^[a-z][a-z0-9+.-]*:\/\/([a-z0-9._-]+|\[[0-9a-f:]+\])(:[0-9]{1,5})?$/;
export const ORIGIN_MAX_LENGTH = 300;
export const HOST_ORIGIN_MAX_LENGTH = 256;
export const LABEL_MAX_LENGTH = 64;
export const TITLE_MAX_LENGTH = 512;
export const BROWSER_BRAND_PATTERN = /^[A-Za-z0-9 ._-]{1,64}$/;
export const EXTENSION_ID_PATTERN = /^[a-p]{32}$/;

export function hasControlCharacter(text: string): boolean {
  return CONTROL_CHARACTER.test(text);
}

export function truncateTitle(title: string): string {
  return Array.from(title.toWellFormed()).slice(0, TITLE_MAX_LENGTH).join("");
}

export function isOrigin(value: string): boolean {
  return value.length <= ORIGIN_MAX_LENGTH && ORIGIN_PATTERN.test(value);
}

export function isLinkRef(value: string): boolean {
  return LINK_REF_PATTERN.test(value);
}

export function isPageUrl(value: string): boolean {
  const rest = value.startsWith("https://") ? value.slice(8) : value.startsWith("http://") ? value.slice(7) : null;
  return rest !== null && rest !== "" && charCount(value) <= MAX_PAGE_URL_CHARS && !PAGE_URL_FORBIDDEN.test(value);
}

export function isSite(value: string): boolean {
  if (value.startsWith("*.")) {
    const domain = value.slice(2);
    return domain.includes(".") && isHost(domain);
  }
  const scheme = value.startsWith("https://") ? "https://" : value.startsWith("http://") ? "http://" : null;
  if (scheme === null) {
    return false;
  }
  const defaultPort = scheme === "https://" ? "443" : "80";
  const authority = value.slice(scheme.length);
  const colon = authority.indexOf(":");
  if (colon === -1) {
    return isHost(authority);
  }
  const port = authority.slice(colon + 1);
  return isHost(authority.slice(0, colon)) && SITE_PORT.test(port) && Number(port) <= 65_535 && port !== defaultPort;
}

function isPagePattern(value: string): boolean {
  const slash = value.indexOf("/");
  const host = slash === -1 ? value : value.slice(0, slash);
  const path = slash === -1 ? "" : value.slice(slash);
  return (
    value.length <= MAX_PAGE_PATTERN_CHARS &&
    isHost(host.startsWith("*.") ? host.slice(2) : host) &&
    PAGE_PATTERN_PATH.test(path)
  );
}

function isHost(host: string): boolean {
  const labels = host.split(".");
  return host.length <= MAX_HOST_LENGTH && labels.every((l) => HOST_LABEL.test(l)) && !/^[0-9]+$/.test(labels.at(-1) ?? "");
}

const str: Check = (value, path) => {
  if (typeof value !== "string") {
    badFrame(`${path} must be a string`);
  }
};

const uintIn =
  (min: number, max: number): Check =>
  (value, path) => {
    if (typeof value !== "number" || !Number.isSafeInteger(value) || value < min || value > max) {
      badFrame(`${path} must be an integer from ${min} to ${max}`);
    }
  };

const strIn =
  (min: number, max: number): Check =>
  (value, path) => {
    const length = typeof value === "string" ? charCount(value) : -1;
    if (length < min || length > max) {
      badFrame(`${path} must be a string of ${min} to ${max} characters`);
    }
  };

const strMax = (max: number): Check => strIn(0, max);
const uint = (max: number): Check => uintIn(0, max);

const UINT32_MAX = 0xffffffff;
const u32 = uint(UINT32_MAX);
const u64 = uint(Number.MAX_SAFE_INTEGER);

const bool: Check = (value, path) => {
  if (typeof value !== "boolean") {
    badFrame(`${path} must be a boolean`);
  }
};

const nullable =
  (inner: Check): Check =>
  (value, path) => {
    if (value !== null) {
      inner(value, path);
    }
  };

const oneOf =
  (allowed: readonly string[]): Check =>
  (value, path) => {
    if (typeof value !== "string" || !allowed.includes(value)) {
      badFrame(`${path} has an unknown value`);
    }
  };

const pattern =
  (re: RegExp, what: string): Check =>
  (value, path) => {
    if (typeof value !== "string" || !re.test(value)) {
      badFrame(`${path} must be ${what}`);
    }
  };

const b64 =
  (length: number): Check =>
  (value, path) => {
    const bytes = typeof value === "string" ? base64urlDecode(value) : null;
    if (bytes === null || bytes.length !== length) {
      badFrame(`${path} must be ${length} bytes of base64url`);
    }
  };

const arrayOf =
  (inner: Check, max = Number.MAX_SAFE_INTEGER, min = 0): Check =>
  (value, path) => {
    if (!Array.isArray(value) || value.length > max || value.length < min) {
      badFrame(`${path} must be an array of ${min} to ${max} items`);
    }
    value.forEach((item, i) => inner(item, `${path}[${i}]`));
  };

const obj =
  (shape: Record<string, Check>, optional: Record<string, Check> = {}): Check =>
  (value, path) => {
    if (!isObject(value)) {
      badFrame(`${path} must be an object`);
    }
    for (const key of Object.keys(value)) {
      if (!Object.hasOwn(shape, key) && !Object.hasOwn(optional, key)) {
        badFrame(`${path} has an unknown key`);
      }
    }
    for (const key of Object.keys(shape)) {
      if (!Object.hasOwn(value, key)) {
        badFrame(`${path}.${key} is missing`);
      }
      shape[key]?.(value[key], `${path}.${key}`);
    }
    for (const key of Object.keys(optional).filter((k) => Object.hasOwn(value, k))) {
      optional[key]?.(value[key], `${path}.${key}`);
    }
  };

const idString = pattern(ID_PATTERN, "an id");
const origin: Check = (value, path) => {
  if (typeof value !== "string" || !isOrigin(value)) {
    badFrame(`${path} must be an origin`);
  }
};
const nonce = b64(32);
const proof = b64(32);
const pairingId = b64(16);
const ecPublicKey = b64(65);
const limits = obj({ max_frame_to_extension: u64, max_frame_to_desktop: u64 });
const capabilities = arrayOf(str);
const errorCode = oneOf(ERROR_CODES);
const title = strMax(TITLE_MAX_LENGTH);
const tabInfo = obj({ tab: idString, title, origin });

const jpegImage: Check = (value, path) => {
  const bytes = typeof value === "string" && JPEG_IMAGE_PATTERN.test(value) ? base64urlDecode(value) : null;
  if (bytes === null || !isJpeg(bytes)) {
    badFrame(`${path} must be a base64url JPEG`);
  }
};

const skippedFrame = obj({ origin: nullable(origin), reason: oneOf(SKIP_REASONS) });
const listTabsResult = obj({ tabs: arrayOf(tabInfo) });
const readPageResult = obj(
  {
    tab: idString,
    origin,
    text: strMax(MAX_PAGE_TEXT_CHARS),
    cursor: nullable(u32),
    skipped_frames: arrayOf(skippedFrame, MAX_SKIPPED_FRAMES),
  },
  { frame_origins: arrayOf(origin, MAX_FRAME_ORIGINS) },
);
const screenshotResult = obj(
  { tab: idString, origin, image: jpegImage, width: u32, height: u32, masked: u32 },
  { frame_origins: arrayOf(origin, MAX_FRAME_ORIGINS) },
);
const tabResult = obj({ tab: idString, origin });
const actionResult = obj(
  {
    tab: idString,
    origin,
    effect: oneOf(ACTION_EFFECTS),
    selected: nullable(arrayOf(strMax(MAX_OPTION_CHARS), MAX_OPTIONS)),
    dialog: nullable(oneOf(DIALOG_KINDS)),
    target: nullable(obj({ role: pattern(AX_ROLE_PATTERN, "an accessibility role"), name: strMax(MAX_TARGET_NAME_CHARS) })),
    length_before: nullable(u32),
    length_after: nullable(u32),
  },
  {
    frame_origin: origin,
    control: obj({
      before: arrayOf(oneOf(CONTROL_STATES), MAX_CONTROL_STATES),
      after: nullable(arrayOf(oneOf(CONTROL_STATES), MAX_CONTROL_STATES)),
    }),
  },
);
const waitResult = obj({ tab: idString, met: bool });
const closedTabResult = obj({ tab: idString });
const linkRef = pattern(LINK_REF_PATTERN, "a link ref");
const pageUrl: Check = (value, path) => {
  if (typeof value !== "string" || !isPageUrl(value)) {
    badFrame(`${path} must be a page url`);
  }
};
const site: Check = (value, path) => {
  if (typeof value !== "string" || !isSite(value)) {
    badFrame(`${path} must be a site`);
  }
};
const sitesPolicy = obj({ mode: oneOf(SITES_MODES), rules: arrayOf(site, MAX_SITE_RULES) });
const pagePattern: Check = (value, path) => {
  if (typeof value !== "string" || !isPagePattern(value)) {
    badFrame(`${path} must be a page pattern`);
  }
};

const opResult: Check = (value, path) => {
  obj({ result: () => undefined, error: nullable(errorCode) })(value, path);
  const body = value as JsonObject;
  if ((body["result"] === null) === (body["error"] === null)) {
    badFrame(`${path} must carry exactly one of result and error`);
  }
  const result = body["result"];
  if (result !== null) {
    if (isObject(result) && Object.hasOwn(result, "tabs")) {
      listTabsResult(result, `${path}.result`);
    } else if (isObject(result) && Object.hasOwn(result, "image")) {
      screenshotResult(result, `${path}.result`);
    } else if (isObject(result) && Object.hasOwn(result, "text")) {
      readPageResult(result, `${path}.result`);
    } else if (isObject(result) && Object.hasOwn(result, "effect")) {
      actionResult(result, `${path}.result`);
    } else if (isObject(result) && Object.hasOwn(result, "met")) {
      waitResult(result, `${path}.result`);
    } else if (isObject(result) && Object.hasOwn(result, "origin")) {
      tabResult(result, `${path}.result`);
    } else {
      closedTabResult(result, `${path}.result`);
    }
  }
};

const OP_FIELDS: Record<Op, readonly (readonly string[])[]> = {
  list_tabs: [[]],
  read_page: [["tab"], ["tab", "cursor"]],
  screenshot: [["tab"]],
  navigate: [["tab", "link"], ["tab", "url"]],
  open_tab: [["tab", "link"]],
  close_tab: [["tab"]],
  scroll: [["tab", "direction"]],
};
const OP_ARGUMENTS = ["tab", "cursor", "link", "url", "direction"] as const;

const screenAxis = uint(SCREEN_AXIS_MAX);
const screenPoint = arrayOf(screenAxis, 2, 2);
const screenRegion: Check = (value, path) => {
  arrayOf(screenAxis, 4, 4)(value, path);
  const [x0 = 0, y0 = 0, x1 = 0, y1 = 0] = value as number[];
  if (x1 <= x0 || y1 <= y0) {
    badFrame(`${path} must end right of and below its start`);
  }
};

const opCall: Check = (value, path) => {
  obj({
    op: oneOf(OPS),
    tab: nullable(idString),
    cursor: nullable(u32),
    link: nullable(linkRef),
    url: nullable(pageUrl),
    direction: nullable(oneOf(SCROLL_DIRECTIONS)),
  }, { new_site: bool, coordinate: screenPoint, region: screenRegion })(value, path);
  const body = value as JsonObject;
  if (Object.hasOwn(body, "coordinate") && body["op"] !== "scroll") {
    badFrame(`${path}.coordinate goes only with scroll`);
  }
  if (Object.hasOwn(body, "region") && body["op"] !== "screenshot") {
    badFrame(`${path}.region goes only with screenshot`);
  }
  const given = OP_ARGUMENTS.filter((key) => body[key] !== null).join(",");
  if (!OP_FIELDS[body["op"] as Op].some((fields) => fields.join(",") === given)) {
    badFrame(`${path} has arguments its op does not take`);
  }
  if (body["new_site"] === true && body["url"] === null) {
    badFrame(`${path}.new_site needs a url`);
  }
};

const TAB_ONLY_EVENTS: readonly EventKind[] = ["consent.pending", "action.started"];
const SITE_EVENTS: readonly EventKind[] = ["site.approved", "site.denied", "screenshots.request"];

const eventBody: Check = (value, path) => {
  obj({
    kind: oneOf(EVENT_KINDS),
    tab: nullable(idString),
    origin: nullable(origin),
    title: nullable(title),
    blocker: nullable(pattern(EXTENSION_ID_PATTERN, "an extension id")),
  })(value, path);
  const body = value as JsonObject;
  if (body["title"] !== null && body["kind"] !== "tab.added") {
    badFrame(`${path}.title is only allowed with tab.added`);
  }
  if (SITE_EVENTS.includes(body["kind"] as EventKind) && (body["tab"] !== null || body["origin"] === null)) {
    badFrame(`${path} ${String(body["kind"])} carries an origin and no tab`);
  }
  if (body["kind"] === "screenshots.request" && body["blocker"] !== null) {
    badFrame(`${path} screenshots.request carries no blocker`);
  }
  if (body["kind"] === "nav.navigated" && (body["tab"] === null || body["origin"] === null)) {
    badFrame(`${path} nav.navigated carries a tab and an origin`);
  }
  if (
    TAB_ONLY_EVENTS.includes(body["kind"] as EventKind) &&
    (body["tab"] === null || body["origin"] !== null || body["blocker"] !== null)
  ) {
    badFrame(`${path} ${String(body["kind"])} carries a tab and nothing else`);
  }
};

const hostPath: Check = (value, path) => {
  strIn(1, MAX_HOST_PATH_CHARS)(value, path);
  const text = value as string;
  if (!ABSOLUTE_PATH.test(text) || hasControlCharacter(text) || text.split(/[\\/]/).includes("..")) {
    badFrame(`${path} must be an absolute path without control characters or parent segments`);
  }
};

const uploadArgs: Check = (value, path) => {
  obj({ element: linkRef, files: arrayOf(obj({ path: hostPath, bytes: uint(MAX_UPLOAD_BYTES) }), MAX_UPLOAD_FILES, 1) })(
    value,
    path,
  );
  const files = (value as JsonObject)["files"] as JsonObject[];
  if (files.reduce((total, file) => total + (file["bytes"] as number), 0) > MAX_UPLOAD_BYTES) {
    badFrame(`${path}.files must hold at most ${MAX_UPLOAD_BYTES} bytes in total`);
  }
};

const exactlyOne = (body: JsonObject, keys: readonly string[], path: string): void => {
  if (keys.filter((key) => body[key] !== null).length !== 1) {
    badFrame(`${path} must carry exactly one of ${keys.join(", ")}`);
  }
};

const waitArgs: Check = (value, path) => {
  obj({ ms: nullable(uintIn(1, MAX_WAIT_MS)), text: nullable(strIn(1, MAX_WAIT_TEXT_CHARS)), navigation: nullable(bool) })(
    value,
    path,
  );
  const body = value as JsonObject;
  exactlyOne(body, ["ms", "text", "navigation"], path);
  if (body["navigation"] === false) {
    badFrame(`${path}.navigation is true when given`);
  }
};

const dialogArgs: Check = (value, path) => {
  obj({ accept: bool, prompt_text: nullable(strMax(MAX_ACTION_TEXT_CHARS)) })(value, path);
  const body = value as JsonObject;
  if (body["prompt_text"] !== null && body["accept"] !== true) {
    badFrame(`${path}.prompt_text goes only with accept`);
  }
};

const typeArgs: Check = (value, path) => {
  obj({ element: linkRef, text: strMax(MAX_ACTION_TEXT_CHARS), replace: bool })(value, path);
  const args = value as JsonObject;
  if (args["text"] === "" && args["replace"] !== true) {
    badFrame(`${path}.text must not be empty without replace`);
  }
};

const navigateArgs: Check = (value, path) => {
  obj({ url: nullable(pageUrl), link: nullable(linkRef), history: nullable(oneOf(HISTORY_STEPS)) })(value, path);
  exactlyOne(value as JsonObject, ["url", "link", "history"], path);
};

const ACTION_ARGS: Record<Action, Check> = {
  click: obj({ element: linkRef, button: oneOf(MOUSE_BUTTONS), click_count: uintIn(1, 2) }),
  type: typeArgs,
  select: obj({ element: linkRef, values: arrayOf(strMax(MAX_OPTION_CHARS), MAX_OPTIONS, 1) }),
  press_key: obj({ key: oneOf(KEYS), element: nullable(linkRef) }),
  hover: obj({ element: linkRef }),
  wait: waitArgs,
  dialog_respond: dialogArgs,
  upload: uploadArgs,
  navigate: navigateArgs,
  close_tab: obj({}),
  click_point: obj({ coordinate: screenPoint, click_count: uintIn(1, 2), modifiers: arrayOf(oneOf(MODIFIERS), 1) }),
  type_focus: obj({ text: strIn(1, MAX_ACTION_TEXT_CHARS) }),
  press_chord: obj({ key: oneOf(CHORDS), repeat: uintIn(1, MAX_CHORD_REPEAT) }),
};

const actionArgs: Check = (value, path) => {
  const keys = isObject(value) ? Object.keys(value) : [];
  const action = keys[0];
  if (keys.length !== 1 || action === undefined || !(ACTIONS as readonly string[]).includes(action)) {
    badFrame(`${path} must be one known action`);
  }
  ACTION_ARGS[action as Action]((value as JsonObject)[action], `${path}.${action}`);
};

const digest = b64(32);

const preparedReport = obj(
  {
    kind: oneOf(ACTION_KINDS),
    user_step: nullable(oneOf(USER_STEPS)),
    top_origin: origin,
    frame_origin: origin,
    destination_origin: nullable(origin),
    basis_digest: digest,
    action_digest: digest,
  },
  { step_field: strMax(MAX_TARGET_NAME_CHARS) },
);

const opPrepared: Check = (value, path) => {
  obj({ prepare_id: idString, report: nullable(preparedReport), error: nullable(errorCode) })(value, path);
  const body = value as JsonObject;
  if ((body["report"] === null) === (body["error"] === null)) {
    badFrame(`${path} must carry exactly one of report and error`);
  }
};

const BODY_SCHEMAS: Record<FrameType, Check> = {
  "host.hello": obj({ host_version: str, origin: strMax(HOST_ORIGIN_MAX_LENGTH) }),
  "desktop.hello": obj({
    protocol_min: u32,
    protocol_max: u32,
    desktop_version: str,
    capabilities,
    desktop_nonce: nonce,
    instance: pattern(/^[0-9a-f]{16}$/, "16 hex characters"),
    limits,
  }),
  "ext.hello": obj({
    protocol_min: u32,
    protocol_max: u32,
    ext_version: str,
    channel: oneOf(CHANNELS),
    capabilities,
    ext_install_id: pattern(/^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/, "a UUID"),
    pairing_id: nullable(pairingId),
    browser: obj({ brand: pattern(BROWSER_BRAND_PATTERN, "a browser brand"), major: u32 }),
    limits,
    policy: obj({ managed: bool }),
    halted: bool,
    lost_sessions: arrayOf(idString),
  }),
  "pair.request": obj({ commitment: b64(32) }),
  "pair.offer": obj({ pairing_id: pairingId, desktop_pub: ecPublicKey, pair_nonce: nonce }),
  "pair.reveal": obj({ ext_pub: ecPublicKey, ext_nonce: nonce, label: strMax(LABEL_MAX_LENGTH) }),
  "pair.done": obj({ proof }),
  "pair.revoke": obj({ pairing_id: pairingId }),
  "auth.hello": obj({ pairing_id: pairingId, ext_nonce: nonce }),
  "auth.challenge": obj({ proof }),
  "auth.response": obj({ proof }),
  "auth.ok": obj({}),
  "project.active": obj({ project_label: nullable(str) }),
  "session.request": obj({ project_label: str }),
  "session.open": obj({ project_label: str, level: oneOf(LEVELS), sites: sitesPolicy, consent: oneOf(CONSENT_MODES) }),
  "session.policy": obj({ level: oneOf(LEVELS), sites: sitesPolicy, consent: oneOf(CONSENT_MODES) }),
  "session.pages": obj(
    { sensitive_pages: arrayOf(pagePattern, MAX_SESSION_SENSITIVE_PAGES), show_actions: bool },
    { work_from_screenshots: arrayOf(origin, MAX_SITE_RULES) },
  ),
  "session.stop": obj({}),
  "site.request": obj({ origin }),
  "session.close": obj({ reason: oneOf(SESSION_CLOSE_REASONS) }),
  "op.call": opCall,
  "op.result": opResult,
  "op.prepare": obj({ prepare_id: idString, tab: idString, action: actionArgs, ttl_ms: uintIn(1, MAX_PREPARE_TTL_MS) }),
  "op.prepared": opPrepared,
  "op.commit": obj({ prepare_id: idString, action_digest: digest }),
  "op.cancel": obj({ prepare_id: idString }),
  "consent.request": obj({ consent_id: idString, prepare_id: idString, action_digest: digest, task_allowed: bool }),
  "consent.answer": obj({ consent_id: idString, action_digest: digest, answer: oneOf(CONSENT_ANSWERS) }),
  event: eventBody,
  error: obj({ code: errorCode }),
  bye: obj({ reason: oneOf(BYE_REASONS) }),
};

const ENVELOPE_KEYS = ["v", "type", "id", "re", "seq", "session", "body", "mac"] as const;
const MAC_PATTERN = /^[A-Za-z0-9_-]{43}$/;

export function parseEnvelope(value: unknown): Envelope {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    badFrame("frame must be an object");
  }
  const record = value as Record<string, unknown>;
  const keys = Object.keys(record);
  if (keys.length !== ENVELOPE_KEYS.length || !ENVELOPE_KEYS.every((k) => Object.hasOwn(record, k))) {
    badFrame("envelope must have exactly the eight keys");
  }
  const { v, type, id, re, seq, session, body, mac } = record;
  if (typeof v !== "number" || !Number.isSafeInteger(v) || v < 0 || v > UINT32_MAX) {
    badFrame("v must be an unsigned 32-bit integer");
  }
  if (typeof type !== "string" || !(FRAME_TYPES as readonly string[]).includes(type)) {
    badFrame("unknown type");
  }
  if (typeof id !== "string" || !ID_PATTERN.test(id)) {
    badFrame("bad id");
  }
  if (re !== null && (typeof re !== "string" || !ID_PATTERN.test(re))) {
    badFrame("bad re");
  }
  if (session !== null && (typeof session !== "string" || !ID_PATTERN.test(session))) {
    badFrame("bad session");
  }
  if (session === null && SESSION_FRAME_TYPES.has(type as FrameType)) {
    badFrame("frame type needs a session");
  }
  if (typeof body !== "string") {
    badFrame("body must be a string");
  }
  if (seq !== null && (typeof seq !== "number" || !Number.isSafeInteger(seq) || seq < 0)) {
    throw new ProtocolError("BAD_MAC", "seq must be null or a counter");
  }
  if (mac !== null && (typeof mac !== "string" || !MAC_PATTERN.test(mac))) {
    throw new ProtocolError("BAD_MAC", "mac must be null or base64url HMAC-SHA-256");
  }
  return { v, type: type as FrameType, id, re, seq, session, body, mac };
}

export function parseBody<T extends FrameType>(type: T, body: string): Bodies[T] {
  let value: JsonValue;
  try {
    value = parseStrictJson(body);
  } catch (error) {
    if (error instanceof JsonError) {
      badFrame(`body: ${error.message}`);
    }
    throw error;
  }
  BODY_SCHEMAS[type](value, "body");
  return value as unknown as Bodies[T];
}

export function macInput(envelope: Envelope): Uint8Array {
  return concatBytes(
    utf8(FRAME_MAC_LABEL),
    lp(String(envelope.v)),
    lp(envelope.type),
    lp(envelope.id),
    lp(envelope.re ?? ""),
    lp(envelope.seq === null ? "" : String(envelope.seq)),
    lp(envelope.session ?? ""),
    lp(envelope.body),
  );
}

export function encodeFrame(envelope: Envelope, maxBytes: number): string {
  const text = JSON.stringify({
    v: envelope.v,
    type: envelope.type,
    id: envelope.id,
    re: envelope.re,
    seq: envelope.seq,
    session: envelope.session,
    body: envelope.body,
    mac: envelope.mac,
  });
  if (utf8Length(text) > maxBytes) {
    throw new ProtocolError("FRAME_TOO_LARGE", "outgoing frame over the limit");
  }
  return text;
}

export interface VersionRange {
  min: number;
  max: number;
}

export type UpdateSide = "UPDATE_EXTENSION" | "UPDATE_DESKTOP";

export const LOCAL_RANGE: VersionRange = { min: PROTOCOL_PREVIOUS ?? PROTOCOL_CURRENT, max: PROTOCOL_CURRENT };

export function negotiate(
  extension: VersionRange,
  desktop: VersionRange,
): { ok: true; version: number } | { ok: false; update: UpdateSide } {
  const high = Math.min(extension.max, desktop.max);
  const low = Math.max(extension.min, desktop.min);
  if (high >= low) {
    return { ok: true, version: high };
  }
  return { ok: false, update: extension.max < desktop.max ? "UPDATE_EXTENSION" : "UPDATE_DESKTOP" };
}

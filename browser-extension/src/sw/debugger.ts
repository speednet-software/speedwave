import { isChordEvent, onMac, SHIFT_MODIFIER, TAB_KEY_CODE } from "./chords.ts";
import { textFingerprintOf } from "./fingerprint.ts";
import { DIALOG_KINDS, hasControlCharacter, type DialogKind, type Level } from "./protocol.ts";
import { getSession } from "./state.ts";
import { field, numberField, stringField } from "./unknown.ts";
import { screenshotSites } from "./verdict.ts";

export const CDP_PROTOCOL_VERSION = "1.3";
export const VIEW_CDP_METHODS = [
  "Target.getTargetInfo",
  "DOMSnapshot.captureSnapshot",
  "Target.setAutoAttach",
  "Page.getFrameTree",
  "Page.getLayoutMetrics",
  "Page.captureScreenshot",
  "DOM.getFrameOwner",
  "DOM.getBoxModel",
] as const;
export const BROWSE_CDP_METHODS = [
  "Page.enable",
  "Page.navigate",
  "Fetch.enable",
  "Fetch.disable",
  "Fetch.continueRequest",
  "Fetch.failRequest",
  "Input.dispatchMouseEvent",
] as const;
const ACT_CDP_METHODS = [
  "Page.bringToFront",
  "Page.handleJavaScriptDialog",
  "Page.getNavigationHistory",
  "Page.navigateToHistoryEntry",
  "Page.reload",
  "Page.createIsolatedWorld",
  "DOM.enable",
  "DOM.disable",
  "DOM.scrollIntoViewIfNeeded",
  "DOM.getContentQuads",
  "DOM.getNodeForLocation",
  "DOM.focus",
  "DOM.setFileInputFiles",
  "DOM.resolveNode",
  "Overlay.enable",
  "Overlay.disable",
  "Overlay.highlightNode",
  "Overlay.highlightRect",
  "Overlay.hideHighlight",
  "Emulation.setFocusEmulationEnabled",
  "Input.dispatchKeyEvent",
  "Input.insertText",
  "Accessibility.getPartialAXTree",
  "Accessibility.getFullAXTree",
  "Runtime.callFunctionOn",
  "Runtime.releaseObject",
] as const;
export const CDP_METHODS = [...VIEW_CDP_METHODS, ...BROWSE_CDP_METHODS, ...ACT_CDP_METHODS] as const;
export type CdpMethod = (typeof CDP_METHODS)[number];
const RELEASING_METHODS: readonly CdpMethod[] = [
  "Fetch.disable",
  "Fetch.continueRequest",
  "Fetch.failRequest",
  "Overlay.hideHighlight",
  "Overlay.disable",
  "DOM.disable",
  "Runtime.releaseObject",
];
const LEVEL_ORDER: readonly Level[] = ["view", "browse", "act"];
const MOUSE_EVENTS = new Set(["mouseMoved", "mousePressed", "mouseReleased"]);
const KEY_EVENTS = new Set(["keyDown", "keyUp", "rawKeyDown"]);
const isolatedWorlds = new Set<string>();
export const ISOLATED_WORLD = "speedwave";
export const SELECT_OPTIONS = `function (values) {
  const wanted = new Set(values);
  const options = Array.from(this.options);
  const picked = options.filter((option) => wanted.has(option.value) || wanted.has(option.label));
  if (picked.length === 0 || (picked.length > 1 && !this.multiple)) {
    return false;
  }
  for (const option of options) {
    option.selected = picked.includes(option);
  }
  this.dispatchEvent(new Event("input", { bubbles: true }));
  this.dispatchEvent(new Event("change", { bubbles: true }));
  return true;
}`;
export const TEXT_FINGERPRINT = `function () {
  return (${textFingerprintOf.toString()})(this.textContent ?? "");
}`;
export const SELECT_CONTENTS = `function () {
  if (this instanceof HTMLInputElement || this instanceof HTMLTextAreaElement) {
    this.select();
    return;
  }
  if (!this.isContentEditable || (this.parentElement !== null && this.parentElement.isContentEditable)) {
    throw new Error("not an editing host");
  }
  const range = this.ownerDocument.createRange();
  range.selectNodeContents(this);
  const selection = this.ownerDocument.getSelection();
  selection.removeAllRanges();
  selection.addRange(range);
}`;
export const VISIBILITY_STATE = `function () {
  return (this.ownerDocument ?? this).visibilityState;
}`;
const WORLD_FUNCTIONS = [SELECT_OPTIONS, TEXT_FINGERPRINT, SELECT_CONTENTS, VISIBILITY_STATE];
export const CDP_COMMAND_TIMEOUT_MS = 20_000;
const BLOCKED_ATTACH = /another debugger|chrome-extension:\/\//i;
const EXTENSION_FRAME_URL = /^chrome-extension:\/\/([a-p]{32})\//;

export class CdpTimeout extends Error {}

export class CdpFailure extends Error {
  readonly method: CdpMethod;

  constructor(method: CdpMethod, message: string) {
    super(message);
    this.method = method;
  }
}
export const CDP_EVENTS = [
  "Target.attachedToTarget",
  "Target.detachedFromTarget",
  "Fetch.requestPaused",
  "Page.frameNavigated",
  "Page.loadEventFired",
  "Page.downloadWillBegin",
  "Page.javascriptDialogOpening",
  "Page.javascriptDialogClosed",
] as const;
const ATTACHMENT = /^\s*attachment\b/i;
export const CDP_SERVER_ERROR = -32000;
export const CDP_SESSION_NOT_FOUND = -32001;
export const SNAPSHOT_PARAMS = { computedStyles: [] };

export interface CdpTarget {
  tabId: number;
  sessionId?: string;
}

export type FrameEvent =
  | { kind: "attached"; sessionId: string; parent: string | null; targetId: string; type: string; url: string }
  | { kind: "detached"; sessionId: string };

export type PageEvent =
  | { kind: "paused"; requestId: string; frameId: string | null; url: string; stage: "request" | "response"; attachment: boolean }
  | { kind: "main_frame_navigated" }
  | { kind: "main_frame_loaded" }
  | { kind: "download"; url: string }
  | { kind: "dialog_opened"; sessionId: string | null; type: DialogKind; message: string }
  | { kind: "dialog_closed" };

export type CdpEvent = FrameEvent | PageEvent;

export async function attachTab(tabId: number): Promise<void> {
  await chrome.debugger.attach({ tabId }, CDP_PROTOCOL_VERSION);
}

export function blockedByExtension(error: unknown): boolean {
  return error instanceof Error && BLOCKED_ATTACH.test(error.message);
}

export async function detachTab(tabId: number): Promise<void> {
  try {
    await chrome.debugger.detach({ tabId });
  } catch {
    return;
  }
}

function debuggee(target: CdpTarget): chrome.debugger.DebuggerSession {
  return target.sessionId === undefined ? { tabId: target.tabId } : { tabId: target.tabId, sessionId: target.sessionId };
}

export async function sendCommand(
  target: CdpTarget,
  method: CdpMethod,
  params: Record<string, unknown>,
  timeoutMs = CDP_COMMAND_TIMEOUT_MS,
): Promise<unknown> {
  if (!(CDP_METHODS as readonly string[]).includes(method)) {
    throw new Error("CDP method not in the allowlist");
  }
  let timer: ReturnType<typeof setTimeout> | undefined;
  try {
    const needed = neededLevel(method, params);
    const session = needed === null ? null : await getSession();
    if (needed !== null && !reaches(session?.level, needed)) {
      throw new Error(`CDP method needs a session at the ${needed} level`);
    }
    checkParams(method, params, screenshotSites(session).length > 0);
    if (method === "DOM.resolveNode" && !isolatedWorlds.has(worldKey(target, params["executionContextId"]))) {
      throw new Error("DOM.resolveNode resolves a node only into the extension's isolated world of this session");
    }
    const timeout = new Promise<never>((_, reject) => {
      timer = setTimeout(() => reject(new CdpTimeout(`${method} timed out`)), timeoutMs);
    });
    const answer = await Promise.race([chrome.debugger.sendCommand(debuggee(target), method, params), timeout]);
    if (method === "Page.createIsolatedWorld") {
      isolatedWorlds.add(worldKey(target, numberField(answer, "executionContextId")));
    }
    return answer;
  } catch (error) {
    if (error instanceof CdpTimeout) {
      throw error;
    }
    throw new CdpFailure(method, error instanceof Error ? error.message : "");
  } finally {
    clearTimeout(timer);
  }
}

function worldKey(target: CdpTarget, context: unknown): string {
  return `${target.tabId}:${target.sessionId ?? ""}:${String(context)}`;
}

function neededLevel(method: CdpMethod, params: Record<string, unknown>): Level | null {
  if (RELEASING_METHODS.includes(method) || (method === "Emulation.setFocusEmulationEnabled" && params["enabled"] === false)) {
    return null;
  }
  if ((ACT_CDP_METHODS as readonly string[]).includes(method) || (method === "Input.dispatchMouseEvent" && params["type"] !== "mouseWheel")) {
    return "act";
  }
  return (BROWSE_CDP_METHODS as readonly string[]).includes(method) ? "browse" : null;
}

function isTab(params: Record<string, unknown>): boolean {
  return (
    params["key"] === "Tab" ||
    params["code"] === "Tab" ||
    params["windowsVirtualKeyCode"] === TAB_KEY_CODE ||
    params["nativeVirtualKeyCode"] === TAB_KEY_CODE
  );
}

function keyText(params: Record<string, unknown>, name: string): boolean {
  const text = params[name];
  return text === undefined || (typeof text === "string" && (!hasControlCharacter(text) || (params["key"] === "Enter" && text === "\r")));
}

function reaches(level: Level | undefined, needed: Level): boolean {
  return level !== undefined && LEVEL_ORDER.indexOf(level) >= LEVEL_ORDER.indexOf(needed);
}

function checkParams(method: CdpMethod, params: Record<string, unknown>, screenWork: boolean): void {
  const refuse = (why: string): never => {
    throw new Error(`${method} ${why}`);
  };
  switch (method) {
    case "Input.dispatchMouseEvent":
      if (params["type"] !== "mouseWheel" && !MOUSE_EVENTS.has(String(params["type"]))) {
        refuse("takes only mouseWheel, mouseMoved, mousePressed and mouseReleased");
      }
      if (!allowsMouseModifiers(params, screenWork)) {
        refuse("takes no modifiers but shift on a pointer event of a session that works from screenshots");
      }
      return;
    case "Input.dispatchKeyEvent":
      if (
        !KEY_EVENTS.has(String(params["type"])) ||
        "commands" in params ||
        !keyText(params, "text") ||
        !keyText(params, "unmodifiedText") ||
        (((params["modifiers"] ?? 0) !== 0 || isTab(params)) && !(screenWork && isChordEvent(params, onMac(navigator.userAgent))))
      ) {
        refuse("takes a key event without commands or a control character, with modifiers or Tab only as a listed chord");
      }
      return;
    case "Runtime.callFunctionOn":
      if (!WORLD_FUNCTIONS.includes(String(params["functionDeclaration"])) || typeof params["objectId"] !== "string") {
        refuse("runs only the extension's own function on a resolved node");
      }
      return;
    case "DOM.resolveNode":
      if (typeof params["executionContextId"] !== "number") {
        refuse("resolves a node only into the extension's isolated world");
      }
      return;
    case "Page.createIsolatedWorld":
      if (params["worldName"] !== ISOLATED_WORLD || "grantUniveralAccess" in params) {
        refuse("creates only the extension's world without universal access");
      }
      return;
    case "DOM.getFrameOwner":
      if (Object.keys(params).join() !== "frameId" || typeof params["frameId"] !== "string") {
        refuse("takes only a frame id");
      }
      return;
    case "DOM.getBoxModel":
      if (Object.keys(params).join() !== "backendNodeId" || typeof params["backendNodeId"] !== "number") {
        refuse("takes only a backend node id");
      }
      return;
    case "Overlay.highlightNode":
      if (field(params["highlightConfig"], "showInfo") !== false) {
        refuse("highlights without the element information");
      }
      return;
    default:
      return;
  }
}

function allowsMouseModifiers(params: Record<string, unknown>, screenWork: boolean): boolean {
  const modifiers = params["modifiers"] ?? 0;
  return modifiers === 0 || (screenWork && modifiers === SHIFT_MODIFIER && params["type"] !== "mouseWheel");
}

export function cdpErrorCode(error: unknown): number | null {
  if (!(error instanceof Error)) {
    return null;
  }
  try {
    const parsed: unknown = JSON.parse(error.message);
    return numberField(parsed, "code");
  } catch {
    return null;
  }
}

export function onCdpEvent(listener: (tabId: number, event: CdpEvent) => void): void {
  chrome.debugger.onEvent.addListener((source, method, params) => {
    if (source.tabId === undefined || !(CDP_EVENTS as readonly string[]).includes(method)) {
      return;
    }
    const event = method.startsWith("Target.") ? frameEvent(source, method, params) : pageEvent(source, method, params);
    if (event !== null) {
      listener(source.tabId, event);
    }
  });
}

function frameEvent(source: chrome.debugger.DebuggerSession, method: string, params: unknown): FrameEvent | null {
  const sessionId = stringField(params, "sessionId");
  if (sessionId === null) {
    return null;
  }
  if (method === "Target.detachedFromTarget") {
    return { kind: "detached", sessionId };
  }
  const info = field(params, "targetInfo");
  const targetId = stringField(info, "targetId");
  const type = stringField(info, "type");
  const url = stringField(info, "url");
  return targetId !== null && type !== null && url !== null
    ? { kind: "attached", sessionId, parent: source.sessionId ?? null, targetId, type, url }
    : null;
}

function pageEvent(source: chrome.debugger.DebuggerSession, method: string, params: unknown): PageEvent | null {
  if (method === "Page.javascriptDialogOpening") {
    const type = stringField(params, "type");
    const known = DIALOG_KINDS.find((kind) => kind === type);
    return known === undefined ? null : { kind: "dialog_opened", sessionId: source.sessionId ?? null, type: known, message: stringField(params, "message") ?? "" };
  }
  if (method === "Page.javascriptDialogClosed") {
    return { kind: "dialog_closed" };
  }
  if (source.sessionId !== undefined) {
    return null;
  }
  if (method === "Page.frameNavigated") {
    return field(field(params, "frame"), "parentId") === undefined ? { kind: "main_frame_navigated" } : null;
  }
  if (method === "Page.loadEventFired") {
    return { kind: "main_frame_loaded" };
  }
  if (method === "Page.downloadWillBegin") {
    const url = stringField(params, "url");
    return url === null ? null : { kind: "download", url };
  }
  const requestId = stringField(params, "requestId");
  const url = stringField(field(params, "request"), "url");
  if (requestId === null || url === null) {
    return null;
  }
  const response = field(params, "responseStatusCode") !== undefined || field(params, "responseErrorReason") !== undefined;
  return {
    kind: "paused",
    requestId,
    frameId: stringField(params, "frameId"),
    url,
    stage: response ? "response" : "request",
    attachment: isAttachment(params),
  };
}

function isAttachment(params: unknown): boolean {
  const headers = field(params, "responseHeaders");
  return (
    Array.isArray(headers) &&
    headers.some(
      (header) =>
        stringField(header, "name")?.toLowerCase() === "content-disposition" &&
        ATTACHMENT.test(stringField(header, "value") ?? ""),
    )
  );
}

export function onTabDetached(listener: (tabId: number, reason: string) => void): void {
  chrome.debugger.onDetach.addListener((source, reason) => {
    if (source.tabId !== undefined) {
      listener(source.tabId, reason);
    }
  });
}

export async function findBlocker(): Promise<string | null> {
  let targets: chrome.debugger.TargetInfo[];
  try {
    targets = await chrome.debugger.getTargets();
  } catch {
    return null;
  }
  for (const target of targets) {
    const id = target.type === "other" ? EXTENSION_FRAME_URL.exec(target.url)?.[1] : undefined;
    if (id !== undefined && id !== chrome.runtime.id) {
      return id;
    }
  }
  return null;
}

import { getSession } from "./state.ts";
import { field, numberField, stringField } from "./unknown.ts";

export const CDP_PROTOCOL_VERSION = "1.3";
export const VIEW_CDP_METHODS = [
  "Target.getTargetInfo",
  "DOMSnapshot.captureSnapshot",
  "Target.setAutoAttach",
  "Page.getFrameTree",
  "Page.getLayoutMetrics",
  "Page.captureScreenshot",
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
export const CDP_METHODS = [...VIEW_CDP_METHODS, ...BROWSE_CDP_METHODS] as const;
export type CdpMethod = (typeof CDP_METHODS)[number];
const RELEASING_METHODS: readonly CdpMethod[] = ["Fetch.disable", "Fetch.continueRequest", "Fetch.failRequest"];
export const CDP_COMMAND_TIMEOUT_MS = 20_000;
const BLOCKED_ATTACH = /another debugger|chrome-extension:\/\//i;
const EXTENSION_FRAME_URL = /^chrome-extension:\/\/([a-p]{32})\//;

export class CdpTimeout extends Error {}
export const CDP_EVENTS = [
  "Target.attachedToTarget",
  "Target.detachedFromTarget",
  "Fetch.requestPaused",
  "Page.frameNavigated",
  "Page.downloadWillBegin",
] as const;
const ATTACHMENT = /^\s*attachment\b/i;
export const CDP_SESSION_NOT_FOUND = -32001;
export const SNAPSHOT_PARAMS = { computedStyles: [] };

export interface CdpTarget {
  tabId: number;
  sessionId?: string;
}

export type FrameEvent =
  | { kind: "attached"; sessionId: string; targetId: string; type: string; url: string }
  | { kind: "detached"; sessionId: string };

export type PageEvent =
  | { kind: "paused"; requestId: string; frameId: string | null; url: string; stage: "request" | "response"; attachment: boolean }
  | { kind: "main_frame_navigated" }
  | { kind: "download"; url: string };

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
  if (needsBrowseLevel(method) && (await getSession())?.level !== "browse") {
    throw new Error("CDP method needs a session at the browse level");
  }
  if (method === "Input.dispatchMouseEvent" && params["type"] !== "mouseWheel") {
    throw new Error("Input.dispatchMouseEvent takes only mouseWheel");
  }
  let timer: ReturnType<typeof setTimeout> | undefined;
  const timeout = new Promise<never>((_, reject) => {
    timer = setTimeout(() => reject(new CdpTimeout(`${method} timed out`)), timeoutMs);
  });
  try {
    return await Promise.race([chrome.debugger.sendCommand(debuggee(target), method, params), timeout]);
  } finally {
    clearTimeout(timer);
  }
}

function needsBrowseLevel(method: CdpMethod): boolean {
  return (BROWSE_CDP_METHODS as readonly string[]).includes(method) && !RELEASING_METHODS.includes(method);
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
    const event = method.startsWith("Target.") ? frameEvent(method, params) : pageEvent(source, method, params);
    if (event !== null) {
      listener(source.tabId, event);
    }
  });
}

function frameEvent(method: string, params: unknown): FrameEvent | null {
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
  return targetId !== null && type !== null && url !== null ? { kind: "attached", sessionId, targetId, type, url } : null;
}

function pageEvent(source: chrome.debugger.DebuggerSession, method: string, params: unknown): PageEvent | null {
  if (source.sessionId !== undefined) {
    return null;
  }
  if (method === "Page.frameNavigated") {
    return field(field(params, "frame"), "parentId") === undefined ? { kind: "main_frame_navigated" } : null;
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

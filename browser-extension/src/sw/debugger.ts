import { field, numberField, stringField } from "./unknown.ts";

export const CDP_PROTOCOL_VERSION = "1.3";
export const CDP_METHODS = [
  "Target.getTargetInfo",
  "DOMSnapshot.captureSnapshot",
  "Target.setAutoAttach",
  "Page.getFrameTree",
  "Page.getLayoutMetrics",
  "Page.captureScreenshot",
] as const;
export type CdpMethod = (typeof CDP_METHODS)[number];
export const CDP_COMMAND_TIMEOUT_MS = 20_000;
const BLOCKED_ATTACH = /another debugger|chrome-extension:\/\//i;
const EXTENSION_FRAME_URL = /^chrome-extension:\/\/([a-p]{32})\//;

export class CdpTimeout extends Error {}
export const CDP_EVENTS = ["Target.attachedToTarget", "Target.detachedFromTarget"] as const;
export const CDP_SESSION_NOT_FOUND = -32001;
export const SNAPSHOT_PARAMS = { computedStyles: [] };

export interface CdpTarget {
  tabId: number;
  sessionId?: string;
}

export type FrameEvent =
  | { kind: "attached"; sessionId: string; targetId: string; type: string; url: string }
  | { kind: "detached"; sessionId: string };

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
  const timeout = new Promise<never>((_, reject) => {
    timer = setTimeout(() => reject(new CdpTimeout(`${method} timed out`)), timeoutMs);
  });
  try {
    return await Promise.race([chrome.debugger.sendCommand(debuggee(target), method, params), timeout]);
  } finally {
    clearTimeout(timer);
  }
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

export function onFrameEvent(listener: (tabId: number, event: FrameEvent) => void): void {
  chrome.debugger.onEvent.addListener((source, method, params) => {
    if (source.tabId === undefined || !(CDP_EVENTS as readonly string[]).includes(method)) {
      return;
    }
    const sessionId = stringField(params, "sessionId");
    if (sessionId === null) {
      return;
    }
    if (method === "Target.detachedFromTarget") {
      listener(source.tabId, { kind: "detached", sessionId });
      return;
    }
    const info = field(params, "targetInfo");
    const targetId = stringField(info, "targetId");
    const type = stringField(info, "type");
    const url = stringField(info, "url");
    if (targetId !== null && type !== null && url !== null) {
      listener(source.tabId, { kind: "attached", sessionId, targetId, type, url });
    }
  });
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

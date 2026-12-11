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

export async function detachTab(tabId: number): Promise<void> {
  try {
    await chrome.debugger.detach({ tabId });
  } catch {
    return;
  }
}

export const CDP_COMMAND_TIMEOUT_MS = 20_000;

export class CdpTimeout extends Error {}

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
    const code = typeof parsed === "object" && parsed !== null ? (parsed as { code?: unknown }).code : undefined;
    return typeof code === "number" ? code : null;
  } catch {
    return null;
  }
}

function text(value: unknown, key: string): string | null {
  const field = typeof value === "object" && value !== null ? (value as Record<string, unknown>)[key] : undefined;
  return typeof field === "string" ? field : null;
}

export function onFrameEvent(listener: (tabId: number, event: FrameEvent) => void): void {
  chrome.debugger.onEvent.addListener((source, method, params) => {
    if (source.tabId === undefined || !(CDP_EVENTS as readonly string[]).includes(method)) {
      return;
    }
    const sessionId = text(params, "sessionId");
    if (sessionId === null) {
      return;
    }
    if (method === "Target.detachedFromTarget") {
      listener(source.tabId, { kind: "detached", sessionId });
      return;
    }
    const info = params?.["targetInfo"];
    const targetId = text(info, "targetId");
    const type = text(info, "type");
    const url = text(info, "url");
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

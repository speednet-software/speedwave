export const CDP_PROTOCOL_VERSION = "1.3";
export const CDP_METHODS = ["Target.getTargetInfo", "DOMSnapshot.captureSnapshot"] as const;
export type CdpMethod = (typeof CDP_METHODS)[number];

export async function attachTab(tabId: number): Promise<void> {
  await chrome.debugger.attach({ tabId }, CDP_PROTOCOL_VERSION);
}

const BLOCKED_ATTACH = /another debugger|chrome-extension:\/\//i;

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

export const CDP_COMMAND_TIMEOUT_MS = 20_000;

export class CdpTimeout extends Error {}

export async function sendCommand(
  tabId: number,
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
    return await Promise.race([chrome.debugger.sendCommand({ tabId }, method, params), timeout]);
  } finally {
    clearTimeout(timer);
  }
}

export function onTabDetached(listener: (tabId: number, reason: string) => void): void {
  chrome.debugger.onDetach.addListener((source, reason) => {
    if (source.tabId !== undefined) {
      listener(source.tabId, reason);
    }
  });
}

const EXTENSION_FRAME_URL = /^chrome-extension:\/\/([a-p]{32})\//;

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

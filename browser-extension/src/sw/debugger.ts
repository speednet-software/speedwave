export const CDP_PROTOCOL_VERSION = "1.3";
export const CDP_METHODS = ["Target.getTargetInfo", "DOMSnapshot.captureSnapshot"] as const;
export type CdpMethod = (typeof CDP_METHODS)[number];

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

export async function sendCommand(tabId: number, method: CdpMethod, params: Record<string, unknown>): Promise<unknown> {
  if (!(CDP_METHODS as readonly string[]).includes(method)) {
    throw new Error("CDP method not in the allowlist");
  }
  return chrome.debugger.sendCommand({ tabId }, method, params);
}

export function onTabDetached(listener: (tabId: number, reason: string) => void): void {
  chrome.debugger.onDetach.addListener((source, reason) => {
    if (source.tabId !== undefined) {
      listener(source.tabId, reason);
    }
  });
}

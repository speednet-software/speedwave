import { sendCommand, type FrameEvent } from "./debugger.ts";

export const AUTO_ATTACH = {
  autoAttach: true,
  waitForDebuggerOnStart: false,
  flatten: true,
  filter: [{ type: "iframe", exclude: false }],
};
const AUTO_ATTACH_OFF = { autoAttach: false, waitForDebuggerOnStart: false, flatten: true };
const AD_FRAME_TYPES = new Set(["root", "child"]);

export interface ChildSession {
  sessionId: string;
  targetId: string;
  url: string;
}

export class FrameSessions {
  private readonly tabs = new Map<number, Map<string, ChildSession>>();
  private readonly pending = new Map<number, Set<Promise<void>>>();
  private readonly timeoutMs: number | undefined;

  constructor(timeoutMs?: number) {
    this.timeoutMs = timeoutMs;
  }

  handle(tabId: number, event: FrameEvent): void {
    if (event.kind === "detached") {
      this.tabs.get(tabId)?.delete(event.sessionId);
      return;
    }
    if (event.type !== "iframe") {
      return;
    }
    const sessions = this.tabs.get(tabId) ?? new Map<string, ChildSession>();
    this.tabs.set(tabId, sessions);
    sessions.set(event.sessionId, { sessionId: event.sessionId, targetId: event.targetId, url: event.url });
    const waiting = this.pending.get(tabId) ?? new Set<Promise<void>>();
    this.pending.set(tabId, waiting);
    const armed: Promise<void> = sendCommand(
      { tabId, sessionId: event.sessionId },
      "Target.setAutoAttach",
      AUTO_ATTACH,
      this.timeoutMs,
    ).then(
      () => undefined,
      () => undefined,
    );
    waiting.add(armed);
    void armed.then(() => waiting.delete(armed));
  }

  async arm(tabId: number, timeoutMs?: number): Promise<void> {
    await sendCommand({ tabId }, "Target.setAutoAttach", AUTO_ATTACH_OFF, timeoutMs);
    await sendCommand({ tabId }, "Target.setAutoAttach", AUTO_ATTACH, timeoutMs);
    for (;;) {
      const waiting = [...(this.pending.get(tabId) ?? [])];
      if (waiting.length === 0) {
        return;
      }
      await Promise.all(waiting);
    }
  }

  list(tabId: number): ChildSession[] {
    return [...(this.tabs.get(tabId)?.values() ?? [])];
  }

  drop(tabId: number, sessionId: string): void {
    this.tabs.get(tabId)?.delete(sessionId);
  }

  forget(tabId: number): void {
    this.tabs.delete(tabId);
  }

  clear(): void {
    this.tabs.clear();
  }
}

export function adFrameIds(frameTree: unknown): string[] {
  const ids: string[] = [];
  const visit = (node: unknown): void => {
    if (typeof node !== "object" || node === null) {
      return;
    }
    const { frame, childFrames } = node as { frame?: unknown; childFrames?: unknown };
    const id = (frame as { id?: unknown } | undefined)?.id;
    const status = (frame as { adFrameStatus?: { adFrameType?: unknown } } | undefined)?.adFrameStatus;
    if (typeof id === "string" && typeof status?.adFrameType === "string" && AD_FRAME_TYPES.has(status.adFrameType)) {
      ids.push(id);
    }
    if (Array.isArray(childFrames)) {
      childFrames.forEach(visit);
    }
  };
  visit((frameTree as { frameTree?: unknown } | null)?.frameTree);
  return ids;
}

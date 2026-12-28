import { sendCommand, type CdpEvent, type CdpTarget } from "./debugger.ts";
import { field, stringField } from "./unknown.ts";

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
  parent: string | null;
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

  handle(tabId: number, event: CdpEvent): void {
    if (event.kind === "detached") {
      this.drop(tabId, event.sessionId);
      return;
    }
    if (event.kind !== "attached" || event.type !== "iframe") {
      return;
    }
    const sessions = this.tabs.get(tabId) ?? new Map<string, ChildSession>();
    this.tabs.set(tabId, sessions);
    sessions.set(event.sessionId, { sessionId: event.sessionId, parent: event.parent, targetId: event.targetId, url: event.url });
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
    const sessions = this.tabs.get(tabId);
    const gone = [sessionId];
    for (let next = gone.pop(); next !== undefined; next = gone.pop()) {
      sessions?.delete(next);
      gone.push(...[...(sessions?.values() ?? [])].filter((child) => child.parent === next).map((child) => child.sessionId));
    }
  }

  forget(tabId: number): void {
    this.tabs.delete(tabId);
    this.pending.delete(tabId);
  }

  clear(): void {
    this.tabs.clear();
    this.pending.clear();
  }
}

export async function adFrames(targets: CdpTarget[], timeoutMs: number | undefined): Promise<Set<string>> {
  return adFramesIn(await frameTrees(targets, timeoutMs));
}

export function frameTrees(targets: CdpTarget[], timeoutMs: number | undefined): Promise<unknown[]> {
  return Promise.all(targets.map((target) => sendCommand(target, "Page.getFrameTree", {}, timeoutMs).catch(() => null)));
}

export function adFramesIn(trees: unknown[]): Set<string> {
  return new Set(trees.flatMap(adFrameIds));
}

function adFrameIds(frameTree: unknown): string[] {
  const ids: string[] = [];
  const visit = (node: unknown): void => {
    const frame = field(node, "frame");
    const id = stringField(frame, "id");
    const adType = stringField(field(frame, "adFrameStatus"), "adFrameType");
    if (id !== null && adType !== null && AD_FRAME_TYPES.has(adType)) {
      ids.push(id);
    }
    const childFrames = field(node, "childFrames");
    if (Array.isArray(childFrames)) {
      childFrames.forEach(visit);
    }
  };
  visit(field(frameTree, "frameTree"));
  return ids;
}

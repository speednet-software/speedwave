import { sendCommand, type CdpTarget } from "./debugger.ts";
import type { FrameSessions } from "./frame-sessions.ts";
import { field, numberField, stringField } from "./unknown.ts";

interface FocusHit {
  session: CdpTarget;
  frame: string | null;
  node: number;
}

export async function focusedNodes(tabId: number, frames: FrameSessions, timeoutMs: () => number): Promise<FocusHit[]> {
  const sessions: { session: CdpTarget; frame: string | null }[] = [
    { session: { tabId }, frame: null },
    ...frames.list(tabId).map((child) => ({ session: { tabId, sessionId: child.sessionId }, frame: child.targetId })),
  ];
  const hits: FocusHit[] = [];
  for (const { session, frame } of sessions) {
    const nodes = field(await sendCommand(session, "Accessibility.getFullAXTree", {}, timeoutMs()), "nodes");
    for (const node of Array.isArray(nodes) ? nodes : []) {
      const id = numberField(node, "backendDOMNodeId");
      if (id !== null && stringField(field(node, "role"), "value") !== "RootWebArea" && isFocused(node)) {
        hits.push({ session, frame, node: id });
      }
    }
  }
  return hits;
}

function isFocused(axNode: unknown): boolean {
  const properties = field(axNode, "properties");
  return (
    Array.isArray(properties) && properties.some((p) => stringField(p, "name") === "focused" && field(field(p, "value"), "value") === true)
  );
}

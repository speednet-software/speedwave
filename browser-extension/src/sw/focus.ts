import { cdpErrorCode, CDP_SESSION_NOT_FOUND, sendCommand, type CdpTarget } from "./debugger.ts";
import type { FrameSessions } from "./frame-sessions.ts";
import { field, numberField, stringField } from "./unknown.ts";

export interface FocusHit {
  session: CdpTarget;
  frame: string | null;
  frameUrl: string | null;
  node: number;
}

interface FocusLookup {
  hits: FocusHit[];
  droppedFrame: boolean;
}

export async function focusedNodes(tabId: number, frames: FrameSessions, timeoutMs: () => number): Promise<FocusLookup> {
  const sessions: { session: CdpTarget; frame: string | null; frameUrl: string | null }[] = [
    { session: { tabId }, frame: null, frameUrl: null },
    ...frames.list(tabId).map((child) => ({ session: { tabId, sessionId: child.sessionId }, frame: child.targetId, frameUrl: child.url })),
  ];
  const hits: FocusHit[] = [];
  let droppedFrame = false;
  for (const { session, frame, frameUrl } of sessions) {
    const tree = await axTree(tabId, frames, session, timeoutMs());
    if (tree === null) {
      droppedFrame = true;
      continue;
    }
    const nodes = field(tree, "nodes");
    for (const node of Array.isArray(nodes) ? nodes : []) {
      const id = numberField(node, "backendDOMNodeId");
      if (id !== null && stringField(field(node, "role"), "value") !== "RootWebArea" && isFocused(node)) {
        hits.push({ session, frame, frameUrl, node: id });
      }
    }
  }
  return { hits, droppedFrame };
}

export function soleFocus(lookup: FocusLookup): FocusHit | null {
  const [hit] = lookup.hits;
  return lookup.droppedFrame || lookup.hits.length !== 1 || hit === undefined ? null : hit;
}

async function axTree(tabId: number, frames: FrameSessions, session: CdpTarget, timeoutMs: number): Promise<unknown> {
  try {
    return await sendCommand(session, "Accessibility.getFullAXTree", {}, timeoutMs);
  } catch (error) {
    if (session.sessionId === undefined || cdpErrorCode(error) !== CDP_SESSION_NOT_FOUND) {
      throw error;
    }
    frames.drop(tabId, session.sessionId);
    return null;
  }
}

function isFocused(axNode: unknown): boolean {
  const properties = field(axNode, "properties");
  return (
    Array.isArray(properties) && properties.some((p) => stringField(p, "name") === "focused" && field(field(p, "value"), "value") === true)
  );
}

import { cdpErrorCode, CDP_SESSION_NOT_FOUND, CdpTimeout, sendCommand, type CdpTarget } from "./debugger.ts";
import type { FrameSessions } from "./frame-sessions.ts";
import { MAX_FRAME_ORIGINS } from "./protocol.ts";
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

type FocusSource = Omit<FocusHit, "node">;

interface FrameOwnerAt {
  session: CdpTarget;
  frameId: string;
}

interface DocumentFocus {
  source: FocusSource;
  owner: FrameOwnerAt | null;
  nodes: number[];
}

interface SessionRead {
  documents: DocumentFocus[];
  dropped: boolean;
}

export async function focusedNodes(tabId: number, frames: FrameSessions, timeoutMs: () => number): Promise<FocusLookup> {
  const children = frames.list(tabId);
  const childFrames = new Set(children.map((child) => child.targetId));
  const sessions: { source: FocusSource; owner: FrameOwnerAt | null }[] = [
    { source: { session: { tabId }, frame: null, frameUrl: null }, owner: null },
    ...children.map((child) => ({
      source: { session: { tabId, sessionId: child.sessionId }, frame: child.targetId, frameUrl: child.url },
      owner: { session: child.parent === null ? { tabId } : { tabId, sessionId: child.parent }, frameId: child.targetId },
    })),
  ];
  const documents: DocumentFocus[] = [];
  let droppedFrame = false;
  let budget = MAX_FRAME_ORIGINS;
  for (const { source, owner } of sessions) {
    const read = await readSession(tabId, frames, source, owner, childFrames, budget, timeoutMs);
    documents.push(...read.documents);
    budget -= Math.max(read.documents.length - 1, 0);
    droppedFrame ||= read.dropped;
  }
  const owners = await Promise.all(documents.filter((d) => d.nodes.length > 0 && d.owner !== null).map((d) => ownerNode(d.owner, timeoutMs())));
  const hits = documents
    .flatMap((d) => d.nodes.map((node) => ({ ...d.source, node })))
    .filter((hit) => !owners.some((owner) => owner !== null && sameSession(owner.session, hit.session) && owner.node === hit.node));
  return { hits, droppedFrame };
}

export function soleFocus(lookup: FocusLookup): FocusHit | null {
  const [hit] = lookup.hits;
  return lookup.droppedFrame || lookup.hits.length !== 1 || hit === undefined ? null : hit;
}

async function readSession(
  tabId: number,
  frames: FrameSessions,
  source: FocusSource,
  owner: FrameOwnerAt | null,
  childFrames: Set<string>,
  budget: number,
  timeoutMs: () => number,
): Promise<SessionRead> {
  const read: SessionRead = { documents: [], dropped: false };
  const root = await sessionCommand(tabId, frames, source.session, "Accessibility.getFullAXTree", {}, timeoutMs());
  const tree = root === null ? null : await sessionCommand(tabId, frames, source.session, "Page.getFrameTree", {}, timeoutMs());
  if (root === null || tree === null) {
    read.dropped = true;
  } else {
    read.documents.push({ source, owner, nodes: focusedIn(root) });
    const local = localFrames(tree, childFrames);
    read.dropped = local.length > budget;
    for (const frameId of local.slice(0, budget)) {
      const nodes = await frameFocus(source.session, frameId, timeoutMs());
      read.dropped ||= nodes === null;
      read.documents.push({ source, owner: { session: source.session, frameId }, nodes: nodes ?? [] });
    }
  }
  return read;
}

async function sessionCommand(
  tabId: number,
  frames: FrameSessions,
  session: CdpTarget,
  method: "Accessibility.getFullAXTree" | "Page.getFrameTree",
  params: Record<string, unknown>,
  timeoutMs: number,
): Promise<unknown> {
  let answer: unknown = null;
  try {
    answer = await sendCommand(session, method, params, timeoutMs);
  } catch (error) {
    if (session.sessionId === undefined || cdpErrorCode(error) !== CDP_SESSION_NOT_FOUND) {
      throw error;
    }
    frames.drop(tabId, session.sessionId);
  }
  return answer;
}

async function frameFocus(session: CdpTarget, frameId: string, timeoutMs: number): Promise<number[] | null> {
  let nodes: number[] | null = null;
  try {
    nodes = focusedIn(await sendCommand(session, "Accessibility.getFullAXTree", { frameId }, timeoutMs));
  } catch (error) {
    if (error instanceof CdpTimeout || cdpErrorCode(error) === null) {
      throw error;
    }
  }
  return nodes;
}

async function ownerNode(owner: FrameOwnerAt | null, timeoutMs: number): Promise<{ session: CdpTarget; node: number } | null> {
  if (owner === null) {
    return null;
  }
  const node = numberField(await sendCommand(owner.session, "DOM.getFrameOwner", { frameId: owner.frameId }, timeoutMs).catch(() => null), "backendNodeId");
  return node === null ? null : { session: owner.session, node };
}

function localFrames(tree: unknown, childFrames: Set<string>): string[] {
  const ids: string[] = [];
  const visit = (node: unknown): void => {
    const children = field(node, "childFrames");
    for (const child of Array.isArray(children) ? children : []) {
      const id = stringField(field(child, "frame"), "id");
      if (id !== null && !childFrames.has(id)) {
        ids.push(id);
        visit(child);
      }
    }
  };
  visit(field(tree, "frameTree"));
  return ids;
}

function focusedIn(tree: unknown): number[] {
  const nodes = field(tree, "nodes");
  return (Array.isArray(nodes) ? nodes : []).flatMap((node) => {
    const id = numberField(node, "backendDOMNodeId");
    return id !== null && stringField(field(node, "role"), "value") !== "RootWebArea" && isFocused(node) ? [id] : [];
  });
}

function sameSession(a: CdpTarget, b: CdpTarget): boolean {
  return a.tabId === b.tabId && a.sessionId === b.sessionId;
}

function isFocused(axNode: unknown): boolean {
  const properties = field(axNode, "properties");
  return (
    Array.isArray(properties) && properties.some((p) => stringField(p, "name") === "focused" && field(field(p, "value"), "value") === true)
  );
}

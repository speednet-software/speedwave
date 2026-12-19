import { CdpTimeout, sendCommand, SNAPSHOT_PARAMS } from "./debugger.ts";
import { elementOf } from "./elements.ts";
import type { ErrorCode } from "./protocol.ts";
import { asSnapshot, attributeValue, numbers, stringAt, type Snapshot } from "./snapshot.ts";
import { field } from "./unknown.ts";
import type { SessionTab } from "../shared/types.ts";

export type LinkTarget = { url: string; error: null } | { url: null; error: ErrorCode };

export async function resolveLink(tab: SessionTab, link: string, timeoutMs: number): Promise<LinkTarget> {
  const id = linkNode(tab, link);
  if (id === null) {
    return { url: null, error: "STALE_REF" };
  }
  let snapshot: Snapshot;
  try {
    snapshot = asSnapshot(await sendCommand({ tabId: tab.tabId }, "DOMSnapshot.captureSnapshot", SNAPSHOT_PARAMS, timeoutMs));
  } catch (error) {
    return { url: null, error: error instanceof CdpTimeout ? "TIMEOUT" : "TAB_UNAVAILABLE" };
  }
  const url = linkUrl(snapshot, id);
  return url === null ? { url: null, error: "STALE_REF" } : { url, error: null };
}

function linkNode(tab: SessionTab, link: string): number | null {
  const element = elementOf(tab, link);
  if (element !== null) {
    return element.link ? element.node : null;
  }
  const id = Number(link.slice(1));
  return tab.links.includes(id) ? id : null;
}

export function linkUrl(snapshot: Snapshot, backendNodeId: number): string | null {
  const doc = snapshot.documents[0];
  const nodes = field(doc, "nodes");
  const index = numbers(field(nodes, "backendNodeId")).indexOf(backendNodeId);
  if (index === -1 || stringAt(snapshot.strings, numbers(field(nodes, "nodeName"))[index]).toUpperCase() !== "A") {
    return null;
  }
  const attributes = field(nodes, "attributes");
  const href = attributeValue(Array.isArray(attributes) ? attributes[index] : undefined, snapshot.strings, "href");
  const base = stringAt(snapshot.strings, field(doc, "baseURL")) || stringAt(snapshot.strings, field(doc, "documentURL"));
  return href === null ? null : resolveHref(href, base);
}

export function resolveHref(href: string, base: string): string | null {
  return URL.canParse(href, base) ? new URL(href, base).href : null;
}

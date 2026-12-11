import { CdpTimeout, sendCommand, SNAPSHOT_PARAMS } from "./debugger.ts";
import type { ErrorCode } from "./protocol.ts";
import { asSnapshot, attributeValue, numbers, stringAt, type Snapshot } from "./text.ts";
import { field } from "./unknown.ts";
import type { SessionTab } from "../shared/types.ts";

export type LinkTarget = { url: string; error: null } | { url: null; error: ErrorCode };

export async function resolveLink(tab: SessionTab, link: string, timeoutMs: number): Promise<LinkTarget> {
  const id = Number(link.slice(1));
  if (!tab.links.includes(id)) {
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

export function linkUrl(snapshot: Snapshot, backendNodeId: number): string | null {
  for (const doc of snapshot.documents) {
    const nodes = field(doc, "nodes");
    const index = numbers(field(nodes, "backendNodeId")).indexOf(backendNodeId);
    if (index === -1) {
      continue;
    }
    if (stringAt(snapshot.strings, numbers(field(nodes, "nodeName"))[index]).toUpperCase() !== "A") {
      return null;
    }
    const attributes = field(nodes, "attributes");
    const href = attributeValue(Array.isArray(attributes) ? attributes[index] : undefined, snapshot.strings, "href");
    const base = stringAt(snapshot.strings, field(doc, "baseURL")) || stringAt(snapshot.strings, field(doc, "documentURL"));
    if (href === null || !URL.canParse(href, base)) {
      return null;
    }
    return new URL(href, base).href;
  }
  return null;
}

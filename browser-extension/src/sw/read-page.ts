import { CDP_SESSION_NOT_FOUND, cdpErrorCode, CdpTimeout, sendCommand, type CdpTarget } from "./debugger.ts";
import { adFrameIds, type FrameSessions } from "./frame-sessions.ts";
import { pageOf } from "./paging.ts";
import { MAX_SKIPPED_FRAMES, type Bodies } from "./protocol.ts";
import { redactSecrets } from "./secrets.ts";
import { extractPage, type FrameCapture, type PageExtract } from "./text.ts";
import type { SessionTab } from "../shared/types.ts";

type OpResult = Bodies["op.result"];

const SNAPSHOT_PARAMS = { computedStyles: [] };

async function childCaptures(
  tabId: number,
  frames: FrameSessions,
  timeoutMs: number | undefined,
): Promise<{ capture: FrameCapture; target: CdpTarget | null }[]> {
  const read = await Promise.all(
    frames.list(tabId).map(async (child) => {
      const target: CdpTarget = { tabId, sessionId: child.sessionId };
      try {
        const snapshot = await sendCommand(target, "DOMSnapshot.captureSnapshot", SNAPSHOT_PARAMS, timeoutMs);
        return { capture: { snapshot, url: child.url }, target };
      } catch (error) {
        if (cdpErrorCode(error) === CDP_SESSION_NOT_FOUND) {
          frames.drop(tabId, child.sessionId);
          return null;
        }
        return { capture: { snapshot: null, url: child.url }, target: null };
      }
    }),
  );
  return read.filter((entry) => entry !== null);
}

async function adFrames(targets: CdpTarget[], timeoutMs: number | undefined): Promise<Set<string>> {
  const trees = await Promise.all(
    targets.map((target) => sendCommand(target, "Page.getFrameTree", {}, timeoutMs).catch(() => null)),
  );
  return new Set(trees.flatMap(adFrameIds));
}

export async function readPage(
  tab: SessionTab,
  cursor: number | null,
  frames: FrameSessions,
  timeoutMs: number | undefined,
): Promise<OpResult> {
  const tabTarget: CdpTarget = { tabId: tab.tabId };
  let snapshot: unknown;
  try {
    await frames.arm(tab.tabId, timeoutMs);
    snapshot = await sendCommand(tabTarget, "DOMSnapshot.captureSnapshot", SNAPSHOT_PARAMS, timeoutMs);
  } catch (error) {
    return { result: null, error: error instanceof CdpTimeout ? "TIMEOUT" : "TAB_UNAVAILABLE" };
  }
  const children = await childCaptures(tab.tabId, frames, timeoutMs);
  const targets = [tabTarget, ...children.flatMap((c) => (c.target === null ? [] : [c.target]))];
  const ads = await adFrames(targets, timeoutMs);
  let page: PageExtract;
  try {
    page = extractPage([{ snapshot, url: null }, ...children.map((c) => c.capture)], ads);
  } catch {
    return { result: null, error: "INTERNAL" };
  }
  if (page.origin === null) {
    return { result: null, error: "TAB_UNAVAILABLE" };
  }
  const part = pageOf(redactSecrets(page.text), cursor);
  return {
    result: {
      tab: tab.ref,
      origin: page.origin,
      text: part.text,
      cursor: part.cursor,
      skipped_frames: page.skippedFrames.slice(0, MAX_SKIPPED_FRAMES),
    },
    error: null,
  };
}

import { CdpTimeout, sendCommand } from "./debugger.ts";
import { MAX_SKIPPED_FRAMES, type Bodies, type TabInfo } from "./protocol.ts";
import { describeTab, serialized } from "./session.ts";
import { getSession } from "./state.ts";
import { pageOf } from "./paging.ts";
import { extractPage, type PageExtract } from "./text.ts";
import type { SessionState } from "../shared/types.ts";

type OpResult = Bodies["op.result"];

const SNAPSHOT_PARAMS = { computedStyles: [] };

function failure(error: NonNullable<OpResult["error"]>): OpResult {
  return { result: null, error };
}

async function listTabs(session: SessionState, timeoutMs: number | undefined): Promise<OpResult> {
  const tabs: TabInfo[] = await Promise.all(
    session.tabs.map(async (tab) => {
      const live = await describeTab(tab.tabId, timeoutMs).catch(() => null);
      if (live === null || live.origin === null) {
        return { tab: tab.ref, title: tab.title, origin: tab.origin };
      }
      return { tab: tab.ref, title: live.title, origin: live.origin };
    }),
  );
  return { result: { tabs }, error: null };
}

async function readPage(session: SessionState, ref: string | null, timeoutMs: number | undefined): Promise<OpResult> {
  const tab = session.tabs.find((t) => t.ref === ref);
  if (tab === undefined) {
    return failure("TAB_NOT_IN_SESSION");
  }
  let snapshot: unknown;
  try {
    snapshot = await sendCommand(tab.tabId, "DOMSnapshot.captureSnapshot", SNAPSHOT_PARAMS, timeoutMs);
  } catch (error) {
    return failure(error instanceof CdpTimeout ? "TIMEOUT" : "TAB_UNAVAILABLE");
  }
  let page: PageExtract;
  try {
    page = extractPage([{ snapshot, url: null }], new Set());
  } catch {
    return failure("INTERNAL");
  }
  if (page.origin === null) {
    return failure("TAB_UNAVAILABLE");
  }
  const text = pageOf(page.text, null).text;
  return {
    result: { tab: tab.ref, origin: page.origin, text, cursor: null, skipped_frames: page.skippedFrames.slice(0, MAX_SKIPPED_FRAMES) },
    error: null,
  };
}

export async function runOp(
  sessionId: string | null,
  body: Bodies["op.call"],
  timeoutMs?: number,
): Promise<OpResult> {
  const session = await serialized(getSession);
  if (session === null || sessionId === null || session.id !== sessionId) {
    return failure("NO_SESSION");
  }
  switch (body.op) {
    case "list_tabs":
      return listTabs(session, timeoutMs);
    case "read_page":
      return readPage(session, body.tab, timeoutMs);
    case "screenshot":
      return failure("CAPTURE_FAILED");
  }
}

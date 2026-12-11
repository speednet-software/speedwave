import type { CanvasPort } from "./canvas.ts";
import type { FrameSessions } from "./frame-sessions.ts";
import type { Bodies, TabInfo } from "./protocol.ts";
import { readPage } from "./read-page.ts";
import { screenshot } from "./screenshot.ts";
import { describeTab, serialized } from "./session.ts";
import { getSession } from "./state.ts";
import type { SessionState } from "../shared/types.ts";

type OpResult = Bodies["op.result"];

export interface OpContext {
  frames: FrameSessions;
  canvas: CanvasPort;
  timeoutMs: number | undefined;
}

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

export async function runOp(sessionId: string | null, body: Bodies["op.call"], context: OpContext): Promise<OpResult> {
  const session = await serialized(getSession);
  if (session === null || sessionId === null || session.id !== sessionId) {
    return failure("NO_SESSION");
  }
  if (body.op === "list_tabs") {
    return listTabs(session, context.timeoutMs);
  }
  const tab = session.tabs.find((t) => t.ref === body.tab);
  if (tab === undefined) {
    return failure("TAB_NOT_IN_SESSION");
  }
  switch (body.op) {
    case "read_page":
      return readPage(tab, body.cursor, context.frames, context.timeoutMs);
    case "screenshot":
      return screenshot(tab, context.canvas, context.timeoutMs);
  }
}

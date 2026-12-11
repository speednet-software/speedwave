import type { CanvasPort } from "./canvas.ts";
import type { FrameSessions } from "./frame-sessions.ts";
import { failure, type Bodies, type OpResult, type TabInfo } from "./protocol.ts";
import { readPage } from "./read-page.ts";
import { screenshot } from "./screenshot.ts";
import { confirmRead, currentRefusal, describeTab, refusal, serialized, type SessionEnv } from "./session.ts";
import { getSession } from "./state.ts";
import type { SessionState, SessionTab } from "../shared/types.ts";

export interface OpContext {
  frames: FrameSessions;
  canvas: CanvasPort;
  timeoutMs: number | undefined;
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

async function readTab(
  sessionId: string,
  tab: SessionTab,
  body: Bodies["op.call"],
  env: SessionEnv,
  context: OpContext,
): Promise<OpResult> {
  if (tab.originUnconfirmed) {
    const live = await describeTab(tab.tabId, context.timeoutMs).catch(() => null);
    if (live === null) {
      return failure("TAB_UNAVAILABLE");
    }
    const refused = await confirmRead(sessionId, tab.ref, live.origin, env);
    if (refused !== null) {
      return failure(refused);
    }
  }
  const read =
    body.op === "screenshot"
      ? await screenshot(tab, context.canvas, context.timeoutMs)
      : await readPage(tab, body.cursor, context.frames, context.timeoutMs);
  if (read.error !== null) {
    return failure((await currentRefusal(sessionId, tab.ref)) ?? read.error);
  }
  if (read.result === null || !("origin" in read.result)) {
    return read;
  }
  const refused = await confirmRead(sessionId, tab.ref, read.result.origin, env);
  return refused === null ? read : failure(refused);
}

export async function runOp(
  sessionId: string | null,
  body: Bodies["op.call"],
  env: SessionEnv,
  context: OpContext,
): Promise<OpResult> {
  const session = await serialized(getSession);
  if (session === null || sessionId === null || session.id !== sessionId) {
    return failure("NO_SESSION");
  }
  const refused = refusal(session, body.op === "list_tabs" ? null : body.tab);
  if (refused !== null) {
    return failure(refused);
  }
  if (body.op === "list_tabs") {
    return listTabs(session, context.timeoutMs);
  }
  if (body.op !== "read_page" && body.op !== "screenshot") {
    return failure("BROWSE_DISABLED");
  }
  const tab = session.tabs.find((t) => t.ref === body.tab);
  if (tab === undefined) {
    return failure("TAB_NOT_IN_SESSION");
  }
  return readTab(session.id, tab, body, env, context);
}

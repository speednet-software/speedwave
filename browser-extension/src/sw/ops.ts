import { sendCommand } from "./debugger.ts";
import type { Bodies, TabInfo } from "./protocol.ts";
import { describeTab, serialized } from "./session.ts";
import { getSession } from "./state.ts";
import { extractVisibleText } from "./text.ts";
import type { SessionState } from "../shared/types.ts";

type OpResult = Bodies["op.result"];

const SNAPSHOT_PARAMS = { computedStyles: [] };

function failure(error: NonNullable<OpResult["error"]>): OpResult {
  return { result: null, error };
}

async function listTabs(session: SessionState): Promise<OpResult> {
  const tabs: TabInfo[] = [];
  for (const tab of session.tabs) {
    const summary = await describeTab(tab.tabId).catch(() => ({ origin: tab.origin, title: tab.title }));
    tabs.push({ tab: tab.ref, title: summary.title, origin: summary.origin ?? tab.origin });
  }
  return { result: { tabs }, error: null };
}

async function readPage(session: SessionState, ref: string | null): Promise<OpResult> {
  const tab = session.tabs.find((t) => t.ref === ref);
  if (tab === undefined) {
    return failure("TAB_NOT_IN_SESSION");
  }
  let snapshot: unknown;
  try {
    snapshot = await sendCommand(tab.tabId, "DOMSnapshot.captureSnapshot", SNAPSHOT_PARAMS);
  } catch {
    return failure("TAB_UNAVAILABLE");
  }
  let page: ReturnType<typeof extractVisibleText>;
  try {
    page = extractVisibleText(snapshot);
  } catch {
    return failure("INTERNAL");
  }
  if (page.origin === null) {
    return failure("TAB_UNAVAILABLE");
  }
  return { result: { tab: tab.ref, origin: page.origin, text: page.text }, error: null };
}

export async function runOp(sessionId: string | null, body: Bodies["op.call"]): Promise<OpResult> {
  const session = await serialized(getSession);
  if (session === null || sessionId === null || session.id !== sessionId) {
    return failure("NO_SESSION");
  }
  switch (body.op) {
    case "list_tabs":
      return listTabs(session);
    case "read_page":
      return readPage(session, body.tab);
  }
}

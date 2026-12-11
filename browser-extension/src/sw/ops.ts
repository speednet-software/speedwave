import { CdpTimeout, sendCommand } from "./debugger.ts";
import type { Bodies, TabInfo } from "./protocol.ts";
import { confirmOrigin, currentRefusal, describeTab, refusal, serialized, type SessionEnv } from "./session.ts";
import { getSession } from "./state.ts";
import { extractVisibleText } from "./text.ts";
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

async function readPage(
  session: SessionState,
  ref: string | null,
  env: SessionEnv,
  timeoutMs: number | undefined,
): Promise<OpResult> {
  const tab = session.tabs.find((t) => t.ref === ref);
  if (tab === undefined) {
    return failure("TAB_NOT_IN_SESSION");
  }
  if (tab.originUnconfirmed) {
    const live = await describeTab(tab.tabId, timeoutMs).catch(() => null);
    if (live === null) {
      return failure("TAB_UNAVAILABLE");
    }
    const refused = await confirmOrigin(session.id, tab.ref, live.origin, env);
    if (refused !== null) {
      return failure(refused);
    }
  }
  let snapshot: unknown;
  try {
    snapshot = await sendCommand(tab.tabId, "DOMSnapshot.captureSnapshot", SNAPSHOT_PARAMS, timeoutMs);
  } catch (error) {
    const refused = await currentRefusal(session.id, tab.ref);
    return failure(refused ?? (error instanceof CdpTimeout ? "TIMEOUT" : "TAB_UNAVAILABLE"));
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
  const refused = await confirmOrigin(session.id, tab.ref, page.origin, env);
  if (refused !== null) {
    return failure(refused);
  }
  return { result: { tab: tab.ref, origin: page.origin, text: page.text }, error: null };
}

export async function runOp(
  sessionId: string | null,
  body: Bodies["op.call"],
  env: SessionEnv,
  timeoutMs?: number,
): Promise<OpResult> {
  const session = await serialized(getSession);
  if (session === null || sessionId === null || session.id !== sessionId) {
    return failure("NO_SESSION");
  }
  const refused = refusal(session, body.op === "read_page" ? body.tab : null);
  if (refused !== null) {
    return failure(refused);
  }
  switch (body.op) {
    case "list_tabs":
      return listTabs(session, timeoutMs);
    case "read_page":
      return readPage(session, body.tab, env, timeoutMs);
  }
}

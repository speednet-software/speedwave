import { checkTarget } from "./consent.ts";
import type { Deadline } from "./deadline.ts";
import { sendCommand, SNAPSHOT_PARAMS, type PageEvent } from "./debugger.ts";
import type { Clock } from "./link.ts";
import type { ErrorCode } from "./protocol.ts";
import { asSnapshot, numbers, stringAt } from "./snapshot.ts";
import { getAgentNavigations, setAgentNavigation } from "./state.ts";
import { field, stringField } from "./unknown.ts";

export interface NavigationEnv {
  clock: Clock;
  now(): number;
}

interface Navigation {
  mainFrame: string;
  refusal: ErrorCode | null;
  committed(): void;
}

type Paused = Extract<PageEvent, { kind: "paused" }>;

interface Started {
  error: ErrorCode | null;
  loading: boolean;
}

const DECISION_LIMIT_MS = 2_000;
const MARK_VALID_MS = 30_000;
const LOAD_LIMIT_MS = 5_000;
const QUIET_MS = 500;
const SETTLE_LIMIT_MS = 3_000;
const SETTLE_POLL_MS = 250;
const SETTLE_RESERVE_MS = 1_000;
const TEXT_NODE = 3;
const DOCUMENT_STAGES = {
  patterns: [
    { resourceType: "Document", requestStage: "Request" },
    { resourceType: "Document", requestStage: "Response" },
  ],
};
const running = new Map<number, Navigation>();
const loads = new Map<number, () => void>();

export function navigateTab(tabId: number, url: string, deadline: Deadline, env: NavigationEnv): Promise<ErrorCode | null> {
  return guardedNavigation(tabId, deadline, env, () => sendCommand({ tabId }, "Page.navigate", { url }, deadline.left()));
}

export function stepHistory(tabId: number, entry: number | null, deadline: Deadline, env: NavigationEnv): Promise<ErrorCode | null> {
  return guardedNavigation(tabId, deadline, env, async () => {
    if (entry === null) {
      await sendCommand({ tabId }, "Page.reload", {}, deadline.left());
    } else {
      await sendCommand({ tabId }, "Page.navigateToHistoryEntry", { entryId: entry }, deadline.left());
    }
    return { loaderId: "history" };
  });
}

async function guardedNavigation(
  tabId: number,
  deadline: Deadline,
  env: NavigationEnv,
  start: () => Promise<unknown>,
): Promise<ErrorCode | null> {
  const loaded = new Promise<void>((resolve) => loads.set(tabId, resolve));
  try {
    const started = await fetchGuarded(tabId, deadline, env, start);
    if (started.error === null && started.loading) {
      await settle(tabId, loaded, deadline).catch(() => undefined);
    }
    return started.error;
  } finally {
    loads.delete(tabId);
  }
}

async function fetchGuarded(tabId: number, deadline: Deadline, env: NavigationEnv, start: () => Promise<unknown>): Promise<Started> {
  await sendCommand({ tabId }, "Page.enable", {}, deadline.left());
  const mainFrame = await mainFrameId(tabId, deadline.left());
  let committed = (): void => undefined;
  const commit = new Promise<void>((resolve) => {
    committed = resolve;
  });
  const navigation: Navigation = { mainFrame, refusal: null, committed };
  running.set(tabId, navigation);
  try {
    await setAgentNavigation(tabId, env.now() + MARK_VALID_MS);
    await sendCommand({ tabId }, "Fetch.enable", DOCUMENT_STAGES, deadline.left());
    const answer = await start();
    if ((stringField(answer, "errorText") ?? "") !== "") {
      return { error: navigation.refusal ?? "NAVIGATION_FAILED", loading: false };
    }
    const loading = stringField(answer, "loaderId") !== null;
    if (loading) {
      await deadline.wait(commit);
    }
    return { error: null, loading };
  } finally {
    running.delete(tabId);
    await sendCommand({ tabId }, "Fetch.disable", {}).catch(() => undefined);
    await setAgentNavigation(tabId, null).catch(() => undefined);
  }
}

async function settle(tabId: number, loaded: Promise<void>, deadline: Deadline): Promise<void> {
  await within(loaded, Math.min(LOAD_LIMIT_MS, deadline.left() - SETTLE_RESERVE_MS));
  const end = Date.now() + Math.min(SETTLE_LIMIT_MS, deadline.left() - SETTLE_RESERVE_MS);
  let text = await pageText(tabId, end);
  let since = Date.now();
  while (Date.now() - since < QUIET_MS && Date.now() + SETTLE_POLL_MS <= end) {
    await sleep(SETTLE_POLL_MS);
    const next = await pageText(tabId, end);
    if (next !== text) {
      text = next;
      since = Date.now();
    }
  }
}

function within(work: Promise<unknown>, ms: number): Promise<unknown> {
  let timer: ReturnType<typeof setTimeout> | undefined;
  const late = new Promise<void>((resolve) => {
    timer = setTimeout(resolve, Math.max(0, ms));
  });
  return Promise.race([work, late]).finally(() => clearTimeout(timer));
}

function sleep(ms: number): Promise<void> {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

async function pageText(tabId: number, end: number): Promise<string> {
  const snapshot = asSnapshot(await sendCommand({ tabId }, "DOMSnapshot.captureSnapshot", SNAPSHOT_PARAMS, Math.max(1, end - Date.now())));
  return snapshot.documents
    .map((doc) => {
      const nodes = field(doc, "nodes");
      const types = numbers(field(nodes, "nodeType"));
      return numbers(field(nodes, "nodeValue"))
        .filter((_, i) => types[i] === TEXT_NODE)
        .map((value) => stringAt(snapshot.strings, value))
        .join("\n");
    })
    .join("\n");
}

export function mainFrameNavigated(tabId: number): void {
  running.get(tabId)?.committed();
}

export function mainFrameLoaded(tabId: number): void {
  loads.get(tabId)?.();
}

export async function requestPaused(tabId: number, event: Paused, env: NavigationEnv): Promise<void> {
  const navigation = running.get(tabId);
  if (navigation === undefined && !(await agentNavigating(tabId, env))) {
    await sendCommand({ tabId }, "Fetch.continueRequest", { requestId: event.requestId }).catch(() => undefined);
    await sendCommand({ tabId }, "Fetch.disable", {}).catch(() => undefined);
    return;
  }
  const mainFrame = navigation?.mainFrame ?? (await mainFrameId(tabId, DECISION_LIMIT_MS).catch(() => null));
  if (mainFrame !== null && event.frameId !== null && event.frameId !== mainFrame) {
    await sendCommand({ tabId }, "Fetch.continueRequest", { requestId: event.requestId }).catch(() => undefined);
    return;
  }
  const refusal = mainFrame === null ? "TAB_UNAVAILABLE" : await refusalOf(event, env);
  if (refusal === null) {
    await sendCommand({ tabId }, "Fetch.continueRequest", { requestId: event.requestId }).catch(() => undefined);
    return;
  }
  if (navigation !== undefined) {
    navigation.refusal ??= refusal;
  }
  await sendCommand({ tabId }, "Fetch.failRequest", { requestId: event.requestId, errorReason: "BlockedByClient" }).catch(
    () => undefined,
  );
}

function refusalOf(event: Paused, env: NavigationEnv): Promise<ErrorCode | null> {
  if (event.stage === "response") {
    return Promise.resolve(event.attachment ? "NAV_BLOCKED" : null);
  }
  return decide(event.url, env);
}

async function mainFrameId(tabId: number, timeoutMs: number): Promise<string> {
  const id = stringField(field(field(await sendCommand({ tabId }, "Page.getFrameTree", {}, timeoutMs), "frameTree"), "frame"), "id");
  if (id === null) {
    throw new Error("Page.getFrameTree without a main frame id");
  }
  return id;
}

async function agentNavigating(tabId: number, env: NavigationEnv): Promise<boolean> {
  const until = (await getAgentNavigations())[String(tabId)];
  return until !== undefined && until > env.now() && until <= env.now() + MARK_VALID_MS;
}

function decide(url: string, env: NavigationEnv): Promise<ErrorCode | null> {
  let timer: unknown;
  const late = new Promise<ErrorCode>((resolve) => {
    timer = env.clock.setTimeout(() => resolve("TIMEOUT"), DECISION_LIMIT_MS);
  });
  return Promise.race([checkTarget(url, null), late]).finally(() => env.clock.clearTimeout(timer));
}

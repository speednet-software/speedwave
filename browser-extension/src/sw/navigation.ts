import { checkTarget } from "./consent.ts";
import type { Deadline } from "./deadline.ts";
import { sendCommand, type PageEvent } from "./debugger.ts";
import type { Clock } from "./link.ts";
import type { ErrorCode } from "./protocol.ts";
import { getAgentNavigations, setAgentNavigation } from "./state.ts";
import { stringField } from "./unknown.ts";

export interface NavigationEnv {
  clock: Clock;
  now(): number;
}

interface Navigation {
  refusal: ErrorCode | null;
  committed(): void;
}

type Paused = Extract<PageEvent, { kind: "paused" }>;

const DECISION_LIMIT_MS = 2_000;
const MARK_VALID_MS = 30_000;
const DOCUMENT_STAGES = {
  patterns: [
    { resourceType: "Document", requestStage: "Request" },
    { resourceType: "Document", requestStage: "Response" },
  ],
};
const running = new Map<number, Navigation>();

export async function navigateTab(tabId: number, url: string, deadline: Deadline, env: NavigationEnv): Promise<ErrorCode | null> {
  await sendCommand({ tabId }, "Page.enable", {}, deadline.left());
  let committed = (): void => undefined;
  const commit = new Promise<void>((resolve) => {
    committed = resolve;
  });
  const navigation: Navigation = { refusal: null, committed };
  running.set(tabId, navigation);
  try {
    await setAgentNavigation(tabId, env.now() + MARK_VALID_MS);
    await sendCommand({ tabId }, "Fetch.enable", DOCUMENT_STAGES, deadline.left());
    const answer = await sendCommand({ tabId }, "Page.navigate", { url }, deadline.left());
    if ((stringField(answer, "errorText") ?? "") !== "") {
      return navigation.refusal ?? "NAVIGATION_FAILED";
    }
    if (stringField(answer, "loaderId") !== null) {
      await deadline.wait(commit);
    }
    return null;
  } finally {
    running.delete(tabId);
    await sendCommand({ tabId }, "Fetch.disable", {}).catch(() => undefined);
    await setAgentNavigation(tabId, null).catch(() => undefined);
  }
}

export function mainFrameNavigated(tabId: number): void {
  running.get(tabId)?.committed();
}

export async function requestPaused(tabId: number, event: Paused, env: NavigationEnv): Promise<void> {
  const navigation = running.get(tabId);
  if (navigation === undefined && !(await agentNavigating(tabId, env))) {
    await sendCommand({ tabId }, "Fetch.continueRequest", { requestId: event.requestId }).catch(() => undefined);
    await sendCommand({ tabId }, "Fetch.disable", {}).catch(() => undefined);
    return;
  }
  const refusal = event.stage === "response" ? (event.attachment ? "NAV_BLOCKED" : null) : await decide(event.url, env);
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

async function agentNavigating(tabId: number, env: NavigationEnv): Promise<boolean> {
  const until = (await getAgentNavigations())[String(tabId)];
  return until !== undefined && until > env.now() && until <= env.now() + MARK_VALID_MS;
}

function decide(url: string, env: NavigationEnv): Promise<ErrorCode | null> {
  let timer: unknown;
  const late = new Promise<ErrorCode>((resolve) => {
    timer = env.clock.setTimeout(() => resolve("TIMEOUT"), DECISION_LIMIT_MS);
  });
  return Promise.race([checkTarget(url), late]).finally(() => env.clock.clearTimeout(timer));
}

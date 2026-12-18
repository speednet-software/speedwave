import { actionDigest } from "./action-digest.ts";
import { trackOp } from "./badge.ts";
import { base64urlEncode } from "./bytes.ts";
import { BROWSE_OP_DEADLINE_MS, Deadline } from "./deadline.ts";
import { closeDownloadWindow, openDownloadWindow } from "./downloads.ts";
import { execute } from "./execute.ts";
import type { FrameSessions } from "./frame-sessions.ts";
import type { ActionTarget, Gathered } from "./action-target.ts";
import { gather, type GatherContext } from "./gather.ts";
import type { NavigationEnv } from "./navigation.ts";
import type { PageWatch } from "./page-watch.ts";
import { failure, type Bodies, type ErrorCode, type OpResult } from "./protocol.ts";
import { confirmRead, describeTab, recordPasswords, refusal, serialized, type SessionEnv } from "./session.ts";
import { getConfirmedOrigins, getSession } from "./state.ts";
import { targetVerdict } from "./verdict.ts";
import type { SessionState, SessionTab } from "../shared/types.ts";

export interface ActContext {
  frames: FrameSessions;
  navigation: NavigationEnv;
  watch: PageWatch;
  env: SessionEnv;
}

interface Prepared {
  session: string;
  tab: string;
  body: Bodies["op.prepare"];
  basis: string;
  digest: string;
  expiresAt: number;
  target: ActionTarget | null;
}

type Live = { session: SessionState; tab: SessionTab } | { error: ErrorCode };

const MAX_PREPARED = 64;
const WAIT_MARGIN_MS = 5_000;

const prepared = new Map<string, Prepared>();
const committing = new Map<string, Promise<unknown>>();

export async function prepareAction(sessionId: string, body: Bodies["op.prepare"], context: ActContext): Promise<Bodies["op.prepared"]> {
  const refused = (error: ErrorCode): Bodies["op.prepared"] => ({ prepare_id: body.prepare_id, report: null, error });
  dropExpired(context.navigation.now());
  const deadline = new Deadline(BROWSE_OP_DEADLINE_MS);
  const live = await liveTab(sessionId, body.tab, context, deadline);
  if ("error" in live) {
    return refused(live.error);
  }
  const gathered = await gather(body.action, await gatherContext(live.session, live.tab, context, deadline));
  if (typeof gathered === "string") {
    return refused(gathered);
  }
  await recordPasswords(sessionId, body.tab, gathered.passwords);
  const basis = base64urlEncode(gathered.basis);
  const digest = base64urlEncode(await actionDigest(sessionId, body, gathered.basis));
  remember({
    session: sessionId,
    tab: body.tab,
    body,
    basis,
    digest,
    expiresAt: context.navigation.now() + body.ttl_ms,
    target: gathered.target,
  });
  return {
    prepare_id: body.prepare_id,
    report: {
      kind: gathered.classification.kind,
      user_step: gathered.classification.userStep,
      top_origin: gathered.topOrigin,
      frame_origin: gathered.frameOrigin,
      destination_origin: gathered.destinationOrigin,
      basis_digest: basis,
      action_digest: digest,
    },
    error: null,
  };
}

export function commitAction(sessionId: string, body: Bodies["op.commit"], context: ActContext): Promise<OpResult> {
  const key = keyOf(sessionId, body.prepare_id);
  const tab = prepared.get(key)?.tab ?? "";
  return oneAtATime(keyOf(sessionId, tab), () => {
    const entry = prepared.get(key);
    prepared.delete(key);
    if (entry === undefined || entry.digest !== body.action_digest) {
      return Promise.resolve(failure("NOT_PREPARED"));
    }
    if (context.navigation.now() > entry.expiresAt) {
      return Promise.resolve(failure("PREPARE_EXPIRED"));
    }
    return trackOp(() => commitPrepared(entry, context));
  });
}

export function cancelAction(sessionId: string, body: Bodies["op.cancel"]): void {
  prepared.delete(keyOf(sessionId, body.prepare_id));
}

export function invalidateTab(sessionId: string, tab: string): void {
  for (const [key, entry] of prepared) {
    if (entry.session === sessionId && entry.tab === tab) {
      prepared.delete(key);
    }
  }
}

export function forgetPrepared(keep: (sessionId: string) => boolean = () => false): void {
  for (const [key, entry] of prepared) {
    if (!keep(entry.session)) {
      prepared.delete(key);
    }
  }
}

function oneAtATime<T>(tab: string, run: () => Promise<T>): Promise<T> {
  const result = (committing.get(tab) ?? Promise.resolve()).then(run);
  const settled = result.catch(() => undefined);
  committing.set(tab, settled);
  void settled.then(() => {
    if (committing.get(tab) === settled) {
      committing.delete(tab);
    }
  });
  return result;
}

async function liveTab(sessionId: string, ref: string, context: ActContext, deadline: Deadline): Promise<Live> {
  const session = await serialized(getSession);
  if (session === null || session.id !== sessionId) {
    return { error: "NO_SESSION" };
  }
  if (session.level !== "act") {
    return { error: "ACTION_BLOCKED_BY_POLICY" };
  }
  if (session.sensitivePages === null) {
    return { error: "SESSION_BUSY" };
  }
  const refused = refusal(session, ref);
  if (refused !== null) {
    return { error: refused };
  }
  const tab = session.tabs.find((t) => t.ref === ref);
  if (tab === undefined) {
    return { error: "TAB_NOT_IN_SESSION" };
  }
  const summary = await describeTab(tab.tabId, deadline.left()).catch(() => null);
  if (summary === null) {
    return { error: "TAB_UNAVAILABLE" };
  }
  const moved = await confirmRead(sessionId, ref, summary.origin, context.env, true);
  if (moved !== null) {
    return { error: moved };
  }
  const current = await serialized(getSession);
  const now = current?.tabs.find((t) => t.ref === ref);
  return current === null || now === undefined ? { error: "TAB_NOT_IN_SESSION" } : { session: current, tab: now };
}

async function gatherContext(session: SessionState, tab: SessionTab, context: ActContext, deadline: Deadline): Promise<GatherContext> {
  const confirmed = await getConfirmedOrigins();
  return {
    tab,
    sensitivePages: session.sensitivePages ?? [],
    frames: context.frames,
    allowsFrame: (origin) => targetVerdict(session, origin, confirmed).refusal === null,
    dialog: context.watch.dialog(tab.tabId),
    timeoutMs: () => deadline.left(),
  };
}

function remember(entry: Prepared): void {
  prepared.set(keyOf(entry.session, entry.body.prepare_id), entry);
  for (const key of [...prepared.keys()].slice(0, Math.max(0, prepared.size - MAX_PREPARED))) {
    prepared.delete(key);
  }
}

function dropExpired(now: number): void {
  for (const [key, entry] of prepared) {
    if (now > entry.expiresAt) {
      prepared.delete(key);
    }
  }
}

function keyOf(sessionId: string, prepareId: string): string {
  return `${sessionId}\u0000${prepareId}`;
}

async function commitPrepared(entry: Prepared, context: ActContext): Promise<OpResult> {
  const wait = entry.body.action;
  const deadline = new Deadline("wait" in wait && wait.wait.ms !== null ? wait.wait.ms + WAIT_MARGIN_MS : BROWSE_OP_DEADLINE_MS);
  const live = await liveTab(entry.session, entry.tab, context, deadline);
  if ("error" in live) {
    return failure(live.error);
  }
  if (!("wait" in wait)) {
    invalidateTab(entry.session, entry.tab);
  }
  const { session, tab } = live;
  const gatherFrom = await gatherContext(session, tab, context, deadline);
  const check = async (): Promise<Gathered | ErrorCode> => {
    const fresh = await gather(entry.body.action, { ...gatherFrom, dialog: context.watch.dialog(tab.tabId) });
    if (typeof fresh === "string") {
      return fresh;
    }
    await recordPasswords(entry.session, entry.tab, fresh.passwords);
    if (base64urlEncode(fresh.basis) !== entry.basis) {
      return "TARGET_CHANGED";
    }
    return fresh.classification.userStep === null ? fresh : "USER_STEP";
  };
  await openDownloadWindow(context.navigation.now());
  try {
    return await execute({
      sessionId: entry.session,
      tab,
      action: entry.body.action,
      showActions: session.showActions,
      watch: context.watch,
      browse: { env: context.env, navigation: context.navigation, deadline },
      allowsFrame: gatherFrom.allowsFrame,
      frames: context.frames,
      highlighted: entry.target,
      check,
    });
  } finally {
    await closeDownloadWindow(context.navigation.now());
  }
}

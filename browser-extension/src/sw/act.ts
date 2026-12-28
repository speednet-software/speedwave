import { actionDigest } from "./action-digest.ts";
import { addHistory, clearStep, closeRequests, forgetSteps, showNow, showRequest, showStep, shownRequest } from "./act-panel.ts";
import { trackOp } from "./badge.ts";
import { base64urlEncode } from "./bytes.ts";
import type { CanvasPort } from "./canvas.ts";
import { checkTarget } from "./consent.ts";
import { BROWSE_OP_DEADLINE_MS, Deadline } from "./deadline.ts";
import { closeDownloadWindow, openDownloadWindow } from "./downloads.ts";
import { execute } from "./execute.ts";
import { emulateFocus } from "./focus-emulation.ts";
import type { FrameSessions } from "./frame-sessions.ts";
import type { ActionTarget, Gathered } from "./action-target.ts";
import { gather, type GatherContext } from "./gather.ts";
import type { NavigationEnv } from "./navigation.ts";
import type { PageWatch } from "./page-watch.ts";
import { protectedPage } from "./pages.ts";
import { failure, MAX_TARGET_NAME_CHARS, worksFromScreenshot, type ActionArgs, type Bodies, type ConsentAnswer, type ErrorCode, type OpResult, type UserStep } from "./protocol.ts";
import { forgetFrame, heldFrame, type ScreenFrame } from "./screen-frame.ts";
import { pointCrop } from "./screenshot.ts";
import { actionFailure, confirmRead, describeTab, event, notify, recordPasswords, refusal, serialized, type SessionEnv } from "./session.ts";
import { redactSecrets } from "./secrets.ts";
import { getSession } from "./state.ts";
import { framesAllowedBy, screenshotSites } from "./verdict.ts";
import { actionDescription } from "../shared/descriptions.ts";
import type { ActionRequest, ActionView, PointCrop, SessionState, SessionTab } from "../shared/types.ts";

export interface ActContext {
  frames: FrameSessions;
  navigation: NavigationEnv;
  watch: PageWatch;
  env: SessionEnv;
  canvas: CanvasPort;
  timeoutMs: number | undefined;
  answer(session: string, body: Bodies["consent.answer"]): Promise<void>;
}

interface Prepared {
  session: string;
  tab: string;
  body: Bodies["op.prepare"];
  basis: string;
  digest: string;
  expiresAt: number;
  target: ActionTarget | null;
  userStep: UserStep | null;
  view: ActionView;
  frame: ScreenFrame | null;
  point: { x: number; y: number } | null;
}

type Live = { session: SessionState; tab: SessionTab } | { error: ErrorCode };

const MAX_PREPARED = 64;
const WAIT_MARGIN_MS = 5_000;

const prepared = new Map<string, Prepared>();
const committing = new Map<string, Promise<unknown>>();

export async function prepareAction(sessionId: string, body: Bodies["op.prepare"], context: ActContext): Promise<Bodies["op.prepared"]> {
  const refused = (error: ErrorCode): Bodies["op.prepared"] => ({ prepare_id: body.prepare_id, report: null, error });
  dropExpired(context.navigation.now());
  if (worksFromScreenshot(body.action) && screenshotSites(await serialized(getSession)).length === 0) {
    return refused("ACTION_BLOCKED_BY_POLICY");
  }
  const deadline = new Deadline(BROWSE_OP_DEADLINE_MS);
  const live = await liveTab(sessionId, body.tab, context, deadline);
  if ("error" in live) {
    return refused(live.error);
  }
  const frame = heldFrame(sessionId, body.tab);
  const gathered = await gatherFocus(body.action, gatherContext(live.session, live.tab, context, deadline, frame));
  if (typeof gathered === "string") {
    return refused(gathered);
  }
  const site = await approvedDestination(body.action, gathered);
  if (site !== null) {
    return refused(site);
  }
  await recordPasswords(sessionId, body.tab, gathered.passwords);
  const userStep = gathered.classification.userStep;
  if (userStep === null) {
    await clearStep(sessionId, body.tab);
  } else {
    await showStep({ session: sessionId, tab: body.tab, step: userStep, origin: gathered.topOrigin });
  }
  const basis = base64urlEncode(gathered.basis);
  const digest = base64urlEncode(await actionDigest(sessionId, body, gathered.basis));
  const view = actionView(body, gathered, live.tab);
  remember({
    session: sessionId,
    tab: body.tab,
    body,
    basis,
    digest,
    expiresAt: context.navigation.now() + body.ttl_ms,
    target: gathered.target,
    userStep,
    view,
    frame,
    point: gathered.point,
  });
  if (userStep !== null) {
    await addHistory({ session: sessionId, text: actionDescription(view), outcome: "user_step", origin: view.topOrigin, at: context.navigation.now() });
  }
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
      ...stepField(gathered),
    },
    error: null,
  };
}

export function commitAction(sessionId: string, body: Bodies["op.commit"], context: ActContext): Promise<OpResult> {
  const key = keyOf(sessionId, body.prepare_id);
  const tab = prepared.get(key)?.tab ?? "";
  return oneAtATime(keyOf(sessionId, tab), async () => {
    const entry = prepared.get(key);
    dropPrepared(key);
    if (entry === undefined || entry.digest !== body.action_digest) {
      return failure("NOT_PREPARED");
    }
    forgetFrame(entry.session, entry.tab);
    const result = context.navigation.now() > entry.expiresAt ? failure("PREPARE_EXPIRED") : await trackOp(() => commitPrepared(entry, context));
    await addHistory({
      session: entry.session,
      text: actionDescription(entry.view),
      outcome: result.error ?? "done",
      origin: entry.view.topOrigin,
      at: context.navigation.now(),
    });
    return result;
  });
}

export function cancelAction(sessionId: string, body: Bodies["op.cancel"]): void {
  dropPrepared(keyOf(sessionId, body.prepare_id));
}

export function invalidateTab(sessionId: string, tab: string): void {
  for (const [key, entry] of prepared) {
    if (entry.session === sessionId && entry.tab === tab) {
      dropPrepared(key);
    }
  }
}

export function forgetActions(keep: (sessionId: string) => boolean = () => false): void {
  for (const [key, entry] of prepared) {
    if (!keep(entry.session)) {
      dropPrepared(key);
    }
  }
  void forgetSteps(keep);
}

export async function requestConsent(sessionId: string, body: Bodies["consent.request"], context: ActContext): Promise<void> {
  dropExpired(context.navigation.now());
  const session = await serialized(getSession);
  if (session?.id !== sessionId || session.halted) {
    return;
  }
  const entry = prepared.get(keyOf(sessionId, body.prepare_id));
  if (entry === undefined || entry.digest !== body.action_digest || entry.userStep !== null) {
    return;
  }
  await showConsent(entry, body, await consentCrop(session, entry, context), context);
}

export async function tabNavigated(tabId: number): Promise<void> {
  const session = await serialized(getSession);
  const tab = session?.tabs.find((t) => t.tabId === tabId);
  if (session !== null && tab !== undefined) {
    await clearStep(session.id, tab.ref);
  }
}

export async function answerConsent(consentId: string, digest: string, answer: ConsentAnswer, context: ActContext): Promise<void> {
  if ((await serialized(getSession))?.halted === true) {
    throw new Error("The agent is paused. Resume it before you answer.");
  }
  dropExpired(context.navigation.now());
  const request = shownRequest(consentId);
  if (request === null || request.digest !== digest) {
    throw new Error("This request is no longer waiting for your decision.");
  }
  if (answer === "task" && !request.taskAllowed) {
    throw new Error("This action can only be allowed once.");
  }
  if (answer !== "deny" && request.crop !== null && "error" in request.crop) {
    throw new Error("The panel cannot show the marked place. Deny, and the agent can take a new screenshot.");
  }
  await context.answer(request.session, { consent_id: consentId, action_digest: digest, answer });
  await closeRequests((r) => r.consentId !== consentId);
  if (answer === "deny") {
    await addHistory({
      session: request.session,
      text: actionDescription(request.view),
      outcome: "denied",
      origin: request.view.topOrigin,
      at: context.navigation.now(),
    });
  }
}

async function consentCrop(session: SessionState, entry: Prepared, context: ActContext): Promise<PointCrop | null> {
  const action = entry.body.action;
  if (!("click_point" in action)) {
    return null;
  }
  const tab = session.tabs.find((t) => t.ref === entry.tab);
  const crop =
    tab === undefined || entry.frame === null
      ? "SCREENSHOT_OUTDATED"
      : await pointCrop(
          { tab, frame: entry.frame, coordinate: action.click_point.coordinate, revealed: screenshotSites(session) },
          {
            canvas: context.canvas,
            frames: context.frames,
            allowsFrame: framesAllowedBy(session),
            isProtected: (url) => protectedPage(url, session.sensitivePages ?? []) !== null,
            timeoutMs: context.timeoutMs,
          },
        );
  return typeof crop === "string" ? { error: crop } : { image: base64urlEncode(crop.jpeg), width: crop.width, height: crop.height, dot: crop.dot };
}

async function showConsent(entry: Prepared, body: Bodies["consent.request"], crop: PointCrop | null, context: ActContext): Promise<void> {
  if (prepared.get(keyOf(entry.session, body.prepare_id)) !== entry || (await serialized(getSession))?.halted !== false) {
    return;
  }
  await showRequest({
    consentId: body.consent_id,
    session: entry.session,
    prepareId: body.prepare_id,
    tab: entry.tab,
    digest: entry.digest,
    taskAllowed: body.task_allowed && entry.view.kind !== "delete",
    view: entry.view,
    crop,
  });
  await notify(context.env, entry.session, event("consent.pending", entry.tab));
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

function gatherContext(session: SessionState, tab: SessionTab, context: ActContext, deadline: Deadline, frame: ScreenFrame | null): GatherContext {
  return {
    sessionId: session.id,
    tab,
    sensitivePages: session.sensitivePages ?? [],
    frames: context.frames,
    allowsFrame: framesAllowedBy(session),
    dialog: context.watch.dialog(tab.tabId),
    timeoutMs: () => deadline.left(),
    screen: { frame, sites: screenshotSites(session) },
  };
}

async function gatherFocus(action: ActionArgs, context: GatherContext): Promise<Gathered | ErrorCode> {
  if (!looksUpFocus(action) || context.dialog !== null) {
    return gather(action, context);
  }
  let release: () => Promise<void>;
  try {
    release = await emulateFocus(context.tab.tabId, context.timeoutMs());
  } catch (error) {
    return actionFailure(context.sessionId, context.tab, error);
  }
  try {
    return await gather(action, context);
  } finally {
    await release();
  }
}

function looksUpFocus(action: ActionArgs): boolean {
  return ("press_key" in action && action.press_key.element === null) || "type_focus" in action || "press_chord" in action;
}

function approvedDestination(action: Bodies["op.prepare"]["action"], gathered: Gathered): Promise<ErrorCode | null> {
  if (!("navigate" in action) || action.navigate.history !== null || gathered.destinationUrl === null) {
    return Promise.resolve(null);
  }
  return checkTarget(gathered.destinationUrl, action.navigate.url === null ? null : gathered.destinationUrl);
}

function actionView(body: Bodies["op.prepare"], gathered: Gathered, tab: SessionTab): ActionView {
  return {
    action: body.action,
    kind: gathered.classification.kind,
    name: gathered.name,
    topOrigin: gathered.topOrigin,
    frameOrigin: gathered.frameOrigin,
    destinationOrigin: gathered.destinationOrigin,
    address: "navigate" in body.action ? gathered.destinationUrl : null,
    pageTitle: tab.title,
    row: gathered.row,
    fields: gathered.fields,
  };
}

function remember(entry: Prepared): void {
  prepared.set(keyOf(entry.session, entry.body.prepare_id), entry);
  for (const key of [...prepared.keys()].slice(0, Math.max(0, prepared.size - MAX_PREPARED))) {
    dropPrepared(key);
  }
}

function dropExpired(now: number): void {
  for (const [key, entry] of prepared) {
    if (now > entry.expiresAt) {
      dropPrepared(key);
    }
  }
}

function dropPrepared(key: string): void {
  prepared.delete(key);
  closeStale();
}

function closeStale(): void {
  void closeRequests((request: ActionRequest) => prepared.get(keyOf(request.session, request.prepareId))?.digest === request.digest);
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
  const gatherFrom = gatherContext(session, tab, context, deadline, entry.frame);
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
  await showNow(entry.session, entry.view);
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
      highlighted: worksFromScreenshot(entry.body.action) ? null : entry.target,
      marker: entry.point,
      check,
    });
  } finally {
    await showNow(entry.session, null);
    await closeDownloadWindow(context.navigation.now());
  }
}

function stepField(gathered: Gathered): { step_field?: string } {
  const label = gathered.classification.userStep === null ? "" : [...redactSecrets(gathered.stepField ?? "")].slice(0, MAX_TARGET_NAME_CHARS).join("");
  return label === "" ? {} : { step_field: label };
}

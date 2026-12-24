import { base64urlEncode } from "./bytes.ts";
import type { CanvasPort, Size } from "./canvas.ts";
import { CdpFailure, CdpTimeout, sendCommand, SNAPSHOT_PARAMS, VISIBILITY_STATE, type CdpTarget } from "./debugger.ts";
import { emulateFocus } from "./focus-emulation.ts";
import { FrameScope } from "./frame-scope.ts";
import { adFrames, adFramesIn, frameTrees, type FrameSessions } from "./frame-sessions.ts";
import { canvasSites, maskRects, openFrames, shownOwners, shownPasswords, type Capture, type FrameBox, type FrameOwner, type Rect } from "./mask.ts";
import { webOrigin } from "./origin.ts";
import { failure, isJpeg, MAX_FRAME_ORIGINS, type ErrorCode, type OpResult, type ScreenPoint, type ScreenRegion, type ScreenshotResult } from "./protocol.ts";
import { childCaptures } from "./read-page.ts";
import {
  currentFrame,
  heldFrame,
  layoutMetrics,
  pinched,
  placeOnView,
  rememberFrame,
  sameMetrics,
  samePage,
  shotPage,
  viewPoint,
  type Metrics,
  type ScreenFrame,
  type ShotPage,
} from "./screen-frame.ts";
import { asSnapshot, documentOrigins, documentUrls, numbers, stringAt, type Snapshot } from "./snapshot.ts";
import { mainDocumentOrigin } from "./text.ts";
import { field, numberField, stringField } from "./unknown.ts";
import { callInWorld } from "./world.ts";
import type { SessionTab } from "../shared/types.ts";

const JPEG_QUALITY = 0.7;
const MAX_IMAGE_SIDE = 1568;
const MAX_IMAGE_TILES = 1568;
const TILE_SIDE = 28;
const SHRINK_STEP = 0.99;
const BLOCKED_BY_POLICY = /restricted by policy/i;
const CROP_VIEW: Size = { width: 128, height: 80 };
const CROP_ZOOM = 2.5;
const BACKGROUND_SETTLE_MS = 1000;

interface ShotRequest {
  session: string;
  tab: SessionTab;
  region: ScreenRegion | null;
  revealed: readonly string[];
}

interface CropRequest {
  tab: SessionTab;
  frame: ScreenFrame;
  coordinate: ScreenPoint;
  revealed: readonly string[];
}

interface Crop {
  jpeg: Uint8Array;
  width: number;
  height: number;
  dot: { x: number; y: number };
}

interface ShotEnv {
  canvas: CanvasPort;
  frames: FrameSessions;
  allowsFrame: (origin: string) => boolean;
  isProtected: (url: string) => boolean;
  timeoutMs: number | undefined;
}

interface Shown {
  read: OpResult;
  canvasSites: readonly string[];
  passwords: readonly string[];
}

interface Round {
  capture: Capture;
  urls: (string[] | null)[];
  page: ShotPage;
}

interface Shot {
  viewport: Metrics;
  rounds: Round[];
  png: Uint8Array;
  page: ShotPage;
}

interface Taken {
  shot: Shot;
  behind: boolean;
}

type Retry = "none" | "again" | "behind";

class CaptureError extends Error {
  readonly code: ErrorCode;
  readonly retry: Retry;

  constructor(code: ErrorCode, retry: Retry) {
    super(code);
    this.code = code;
    this.retry = retry;
  }
}

export async function screenshot(request: ShotRequest, env: ShotEnv): Promise<Shown> {
  let outcome: Shown;
  try {
    outcome = await shotResult(request, env);
  } catch (error) {
    outcome = { read: failure(error instanceof CaptureError ? error.code : "INTERNAL"), canvasSites: [], passwords: [] };
  }
  return outcome;
}

export async function pointCrop(request: CropRequest, env: ShotEnv): Promise<Crop | ErrorCode> {
  let outcome: Crop | ErrorCode;
  try {
    outcome = await cropAround(request, env);
  } catch (error) {
    outcome = error instanceof CaptureError ? error.code : "INTERNAL";
  }
  return outcome;
}

async function shotResult(request: ShotRequest, env: ShotEnv): Promise<Shown> {
  const { session, tab, region } = request;
  if (region !== null) {
    checkRegion(heldFrame(session, tab.ref), region);
  }
  const { shot } = await shown(request, env);
  const crop = region === null ? null : viewRect(currentFrame(session, tab.ref, shot.viewport, shot.page) ?? fail("SCREENSHOT_OUTDATED"), region);
  const image = await redact(env.canvas, shot, new Set(request.revealed), (size) => modelPlace(crop, shot.viewport, size));
  if (region === null && shot.page.loader !== null) {
    rememberFrame(session, tab.ref, {
      width: image.width,
      height: image.height,
      metrics: shot.viewport,
      page: shot.page,
      frames: steadyFrames(shot),
      owners: shot.rounds.flatMap((round) => shownOwners(round.capture)),
      masked: viewMasks(shot, request.revealed),
    });
  }
  const origins = visibleFrameOrigins(shot);
  const result: ScreenshotResult = {
    tab: tab.ref,
    origin: shot.page.origin,
    image: base64urlEncode(image.jpeg),
    width: image.width,
    height: image.height,
    masked: image.masked,
    ...(origins.length === 0 ? {} : { frame_origins: origins }),
  };
  return {
    read: { result, error: null },
    canvasSites: region === null ? hiddenCanvases(shot, request.revealed, env.allowsFrame) : [],
    passwords: [...new Set(shot.rounds.flatMap((round) => shownPasswords(round.capture)))],
  };
}

function checkRegion(frame: ScreenFrame | null, [x0, y0, x1, y1]: ScreenRegion): void {
  if (frame === null || x1 > frame.width || y1 > frame.height || x0 >= x1 || y0 >= y1) {
    fail("SCREENSHOT_OUTDATED");
  }
}

async function cropAround({ tab, frame, coordinate, revealed }: CropRequest, env: ShotEnv): Promise<Crop> {
  const { shot } = await shown({ tab, revealed }, env);
  const point = placeOnView(frame, { metrics: shot.viewport, page: shot.page }, coordinate) ?? fail("SCREENSHOT_OUTDATED");
  const view = cropRect(point, shot.viewport);
  const to = { width: Math.round(view.width * CROP_ZOOM), height: Math.round(view.height * CROP_ZOOM) };
  const image = await redact(env.canvas, shot, new Set(revealed), (size) => ({ from: imageRect(view, shot.viewport, size), to }));
  return { jpeg: image.jpeg, width: to.width, height: to.height, dot: { x: (point.x - view.x) * CROP_ZOOM, y: (point.y - view.y) * CROP_ZOOM } };
}

function cropRect(point: { x: number; y: number }, viewport: Metrics): Rect {
  const width = Math.min(CROP_VIEW.width, viewport.clientWidth);
  const height = Math.min(CROP_VIEW.height, viewport.clientHeight);
  return { x: within(point.x - width / 2, viewport.clientWidth - width), y: within(point.y - height / 2, viewport.clientHeight - height), width, height };
}

function within(value: number, max: number): number {
  return Math.min(Math.max(0, value), max);
}

async function shown(request: Pick<ShotRequest, "tab" | "revealed">, env: ShotEnv): Promise<Taken> {
  let taken: Taken;
  try {
    taken = await shownOnce(request, env, false);
  } catch (error) {
    if (!(error instanceof CaptureError) || error.retry === "none") {
      throw error;
    }
    taken = await shownOnce(request, env, error.retry === "behind");
  }
  return taken;
}

async function shownOnce(request: Pick<ShotRequest, "tab" | "revealed">, env: ShotEnv, covered: boolean): Promise<Taken> {
  const taken = await inView(request, env, covered);
  await checkShown(taken, request, env);
  return taken;
}

async function inView({ tab, revealed }: Pick<ShotRequest, "tab" | "revealed">, env: ShotEnv, covered: boolean): Promise<Taken> {
  const front = !covered && (await visible(tab.tabId));
  const behind = !front && revealed.length > 0 && (await flaggedPage(tab, revealed, env));
  if (!front && !behind) {
    fail("TAB_NOT_VISIBLE");
  }
  return { shot: behind ? await inBackground(tab, revealed, env) : await capture(tab, revealed, env), behind };
}

async function inBackground(tab: SessionTab, revealed: readonly string[], env: ShotEnv): Promise<Shot> {
  const release = await emulateFocus(tab.tabId, env.timeoutMs).catch((error: unknown) => fail(error instanceof CdpTimeout ? "TIMEOUT" : "TAB_NOT_VISIBLE"));
  try {
    await sleep(BACKGROUND_SETTLE_MS);
    return await capture(tab, revealed, env);
  } finally {
    await release();
  }
}

async function flaggedPage(tab: SessionTab, revealed: readonly string[], env: ShotEnv): Promise<boolean> {
  try {
    await env.frames.arm(tab.tabId, env.timeoutMs);
  } catch (error) {
    fail(captureFailure(error));
  }
  const children = env.frames.list(tab.tabId);
  const ads = await adFrames([{ tabId: tab.tabId }, ...children.map((child) => ({ tabId: tab.tabId, sessionId: child.sessionId }))], env.timeoutMs);
  const scope = new FrameScope(tab.origin, ads, env.allowsFrame);
  const admitted = children.flatMap((child) => {
    const origin = webOrigin(child.url);
    const allowed = origin !== null && scope.refusal(child.targetId, origin) === null;
    if (allowed) {
      scope.admit(origin);
    }
    return allowed ? [origin] : [];
  });
  return [tab.origin, ...admitted].some((origin) => revealed.includes(origin));
}

async function visible(tabId: number): Promise<boolean> {
  try {
    const tab = await chrome.tabs.get(tabId);
    if (!tab.active) {
      return false;
    }
    const window = await chrome.windows.get(tab.windowId);
    return window.state !== "minimized";
  } catch {
    return false;
  }
}

async function checkShown({ shot, behind }: Taken, { tab, revealed }: Pick<ShotRequest, "tab" | "revealed">, env: ShotEnv): Promise<void> {
  const urls = shot.rounds.flatMap((round) => round.urls);
  if (urls.some((u) => u === null)) {
    fail("CAPTURE_FAILED");
  }
  if (urls.flatMap((u) => u ?? []).some(env.isProtected)) {
    fail("USER_STEP");
  }
  const flagged = flaggedShot(shot, revealed);
  if (behind && !flagged) {
    fail("TAB_NOT_VISIBLE");
  }
  if (!behind && !(await visible(tab.tabId))) {
    retry("TAB_NOT_VISIBLE", "again");
  }
  if (!behind && flagged && !(await documentVisible(shot, tab.tabId, env.timeoutMs))) {
    retry("TAB_NOT_VISIBLE", "behind");
  }
}

function flaggedShot(shot: Shot, revealed: readonly string[]): boolean {
  const frames = shot.rounds.flatMap((round) => openFrames(round.capture, shot.viewport));
  return [shot.page.origin, ...frames.map((box) => box.urlOrigin)].some((origin) => origin !== null && revealed.includes(origin));
}

async function documentVisible(shot: Shot, tabId: number, timeoutMs: number | undefined): Promise<boolean> {
  const main = mainDocument(shot);
  const state = main === null ? null : await callInWorld({ session: { tabId }, ...main }, VISIBILITY_STATE, null, () => timeoutMs).catch((error: unknown) => (error instanceof CdpTimeout ? fail("TIMEOUT") : null));
  return state === "visible";
}

function mainDocument(shot: Shot): { frameId: string; node: number } | null {
  const snapshot = asSnapshot(shot.rounds[0]?.capture.layers[0]?.snapshot);
  const doc = snapshot.documents[0];
  const node = numbers(field(field(doc, "nodes"), "backendNodeId"))[0];
  const frameId = stringAt(snapshot.strings, field(doc, "frameId"));
  return node === undefined || frameId === "" ? null : { frameId, node };
}

function fail(code: ErrorCode): never {
  throw new CaptureError(code, "none");
}

function retry(code: ErrorCode, how: Retry): never {
  throw new CaptureError(code, how);
}

function sleep(ms: number): Promise<void> {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

async function capture(tab: SessionTab, revealed: readonly string[], env: ShotEnv): Promise<Shot> {
  const { frames, timeoutMs } = env;
  const { tabId } = tab;
  const target: CdpTarget = { tabId };
  const run = async (method: Parameters<typeof sendCommand>[1], params: Record<string, unknown>): Promise<unknown> => {
    try {
      return await sendCommand(target, method, params, timeoutMs);
    } catch (error) {
      return fail(captureFailure(error));
    }
  };
  const metrics = async (): Promise<Metrics> => layoutMetrics(await run("Page.getLayoutMetrics", {})) ?? fail("CAPTURE_FAILED");
  const round = async (): Promise<Round> => {
    const snapshot = await run("DOMSnapshot.captureSnapshot", SNAPSHOT_PARAMS);
    const origin = mainDocumentOrigin(snapshot);
    if (origin === null) {
      return fail("CAPTURE_FAILED");
    }
    return captureFrames(tab, snapshot, origin, env);
  };
  try {
    await frames.arm(tabId, timeoutMs);
  } catch (error) {
    fail(captureFailure(error));
  }
  const before = await metrics();
  if (pinched(before) && revealed.length > 0 && (await flaggedPage(tab, revealed, env))) {
    fail("SCREENSHOT_OUTDATED");
  }
  const first = await round();
  const shot = await run("Page.captureScreenshot", {
    format: "png",
    fromSurface: true,
    captureBeyondViewport: false,
    clip: visualClip(before),
  });
  const second = await round();
  const after = await metrics();
  if (!sameMetrics(before, after) || !samePage(first.page, second.page)) {
    retry("CAPTURE_FAILED", "again");
  }
  return { viewport: before, rounds: [first, second], png: pngBytes(shot), page: first.page };
}

function captureFailure(error: unknown): ErrorCode {
  if (error instanceof CdpTimeout) {
    return "TIMEOUT";
  }
  return error instanceof CdpFailure && BLOCKED_BY_POLICY.test(error.message) ? "SCREENSHOT_BLOCKED_BY_BROWSER_POLICY" : "CAPTURE_FAILED";
}

function visualClip(metrics: Metrics): Rect & { scale: number } {
  const zoom = metrics.zoom ?? 1;
  return {
    x: metrics.pageX * zoom,
    y: metrics.pageY * zoom,
    width: metrics.clientWidth * zoom,
    height: metrics.clientHeight * zoom,
    scale: 1,
  };
}

async function captureFrames(tab: SessionTab, snapshot: unknown, origin: string, env: ShotEnv): Promise<Round> {
  const { frames, timeoutMs } = env;
  const { tabId } = tab;
  const children = await childCaptures(tabId, frames, timeoutMs);
  const layers = [
    { session: null, frame: null, parent: null, snapshot },
    ...children.flatMap((c) =>
      c.target === null ? [] : [{ session: c.target.sessionId ?? null, frame: c.capture.frame ?? null, parent: c.parent, snapshot: c.capture.snapshot }],
    ),
  ];
  const targets = children.flatMap((c) => (c.target === null ? [] : [c.target]));
  const trees = await frameTrees([{ tabId }, ...targets], timeoutMs);
  const owners = await frameOwners(tabId, layers, adFramesIn(trees), origin, env);
  const urls = [
    ...layers.map((layer) => documentUrls(layer.snapshot)),
    ...children.flatMap((c) => (c.capture.url === null ? [] : [[c.capture.url]])),
  ];
  return {
    capture: { layers, owners, passwords: tab.passwordFields },
    urls,
    page: shotPage(snapshot, trees[0]) ?? fail("CAPTURE_FAILED"),
  };
}

async function frameOwners(
  tabId: number,
  layers: { session: string | null; parent: string | null; snapshot: unknown }[],
  ads: ReadonlySet<string>,
  origin: string,
  env: ShotEnv,
): Promise<FrameOwner[]> {
  const scope = new FrameScope(origin, ads, env.allowsFrame);
  const asks = layers.flatMap((layer, at) => {
    let parsed: Snapshot;
    try {
      parsed = asSnapshot(layer.snapshot);
    } catch {
      return [];
    }
    const origins = documentOrigins(parsed);
    return parsed.documents.flatMap((doc, index) => {
      const frame = stringAt(parsed.strings, field(doc, "frameId"));
      const docOrigin = origins[index] ?? null;
      if ((at === 0 && index === 0) || frame === "" || scope.refusal(frame, docOrigin) !== null) {
        return [];
      }
      scope.admit(docOrigin);
      return [{ frame, session: index === 0 ? layer.parent : layer.session }];
    });
  });
  const owners = await Promise.all(asks.map((ask) => frameOwner(tabId, ask.frame, ask.session, env.timeoutMs)));
  return owners.flatMap((owner) => (owner === null ? [] : [owner]));
}

async function frameOwner(tabId: number, frame: string, session: string | null, timeoutMs: number | undefined): Promise<FrameOwner | null> {
  const target: CdpTarget = session === null ? { tabId } : { tabId, sessionId: session };
  try {
    const node = numberField(await sendCommand(target, "DOM.getFrameOwner", { frameId: frame }, timeoutMs), "backendNodeId");
    if (node === null) {
      return null;
    }
    return { frame, session, node, box: await sendCommand(target, "DOM.getBoxModel", { backendNodeId: node }, timeoutMs) };
  } catch {
    return null;
  }
}

function pngBytes(value: unknown): Uint8Array {
  const data = stringField(value, "data");
  if (data === null) {
    return fail("CAPTURE_FAILED");
  }
  try {
    return Uint8Array.from(atob(data), (ch) => ch.charCodeAt(0));
  } catch {
    return fail("CAPTURE_FAILED");
  }
}

function viewRect(frame: ScreenFrame, [x0, y0, x1, y1]: ScreenRegion): Rect {
  const start = viewPoint(frame, x0, y0) ?? fail("SCREENSHOT_OUTDATED");
  const end = viewPoint(frame, x1, y1) ?? fail("SCREENSHOT_OUTDATED");
  return { x: start.x, y: start.y, width: end.x - start.x, height: end.y - start.y };
}

async function redact(canvas: CanvasPort, shot: Shot, revealed: ReadonlySet<string>, place: (image: Size) => { from: Rect; to: Size }) {
  try {
    const image = await canvas.decode(shot.png);
    const rects = maskRects(
      shot.rounds.map((round) => round.capture),
      shot.viewport,
      image,
      revealed,
    );
    image.paint(rects);
    const { from, to } = place(image);
    const jpeg = await image.encodeJpeg(JPEG_QUALITY, from, to);
    if (!isJpeg(jpeg)) {
      return fail("REDACTION_FAILED");
    }
    return { jpeg, width: to.width, height: to.height, masked: rects.filter((rect) => overlaps(rect, from)).length };
  } catch {
    return fail("REDACTION_FAILED");
  }
}

function modelPlace(region: Rect | null, viewport: Metrics, image: Size): { from: Rect; to: Size } {
  const from = region === null ? { x: 0, y: 0, width: image.width, height: image.height } : imageRect(region, viewport, image);
  return { from, to: modelSize(from, region !== null) };
}

function imageRect(view: Rect, viewport: Metrics, image: Size): Rect {
  const scaleX = image.width / viewport.clientWidth;
  const scaleY = image.height / viewport.clientHeight;
  const left = Math.max(0, Math.floor(view.x * scaleX));
  const top = Math.max(0, Math.floor(view.y * scaleY));
  const right = Math.min(image.width, Math.ceil((view.x + view.width) * scaleX));
  const bottom = Math.min(image.height, Math.ceil((view.y + view.height) * scaleY));
  return { x: left, y: top, width: Math.max(1, right - left), height: Math.max(1, bottom - top) };
}

function modelSize(image: Size, enlarge: boolean): Size {
  const fit = MAX_IMAGE_SIDE / Math.max(image.width, image.height);
  const size = withinTiles(image, enlarge ? fit : Math.min(1, fit));
  return size.width < image.width && fits(image) ? { width: image.width, height: image.height } : size;
}

function withinTiles(image: Size, start: number): Size {
  let scale = start;
  let size = scaled(image, scale);
  while (tiles(size) > MAX_IMAGE_TILES) {
    scale *= SHRINK_STEP;
    size = scaled(image, scale);
  }
  return size;
}

function fits(size: Size): boolean {
  return Math.max(size.width, size.height) <= MAX_IMAGE_SIDE && tiles(size) <= MAX_IMAGE_TILES;
}

function scaled(image: Size, scale: number): Size {
  return { width: Math.max(1, Math.round(image.width * scale)), height: Math.max(1, Math.round(image.height * scale)) };
}

function tiles(size: Size): number {
  return Math.ceil(size.width / TILE_SIDE) * Math.ceil(size.height / TILE_SIDE);
}

function overlaps(a: Rect, b: Rect): boolean {
  return a.x < b.x + b.width && b.x < a.x + a.width && a.y < b.y + b.height && b.y < a.y + a.height;
}

function steadyFrames(shot: Shot): FrameBox[] {
  const [first, second] = shot.rounds.map((round) => openFrames(round.capture, shot.viewport));
  const key = (box: FrameBox): string => JSON.stringify(box);
  const later = new Set((second ?? []).map(key));
  return (first ?? []).filter((box) => later.has(key(box)));
}

function viewMasks(shot: Shot, revealed: readonly string[]): Rect[] {
  const { clientWidth, clientHeight } = shot.viewport;
  return maskRects(
    shot.rounds.map((round) => round.capture),
    shot.viewport,
    { width: clientWidth, height: clientHeight },
    new Set(revealed),
  );
}

function hiddenCanvases(shot: Shot, revealed: readonly string[], allows: (origin: string) => boolean): readonly string[] {
  const [first] = shot.rounds;
  return first === undefined ? [] : canvasSites(first.capture, shot.viewport, new Set(revealed), allows);
}

function visibleFrameOrigins(shot: Shot): string[] {
  const { clientWidth, clientHeight } = shot.viewport;
  const view = { x: 0, y: 0, width: clientWidth, height: clientHeight };
  const origins = shot.rounds
    .flatMap((round) => openFrames(round.capture, shot.viewport))
    .filter((box) => overlaps(box.content, view))
    .flatMap((box) => (box.origin === null || box.origin === shot.page.origin ? [] : [box.origin]));
  return [...new Set(origins)].slice(0, MAX_FRAME_ORIGINS);
}

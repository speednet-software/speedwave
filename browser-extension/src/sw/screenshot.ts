import { base64urlEncode } from "./bytes.ts";
import type { CanvasPort } from "./canvas.ts";
import { CdpTimeout, sendCommand, SNAPSHOT_PARAMS, type CdpTarget } from "./debugger.ts";
import { FrameScope } from "./frame-scope.ts";
import { adFrames, type FrameSessions } from "./frame-sessions.ts";
import { maskRects, type Capture, type FrameOwner, type Viewport } from "./mask.ts";
import { failure, isJpeg, type ErrorCode, type OpResult } from "./protocol.ts";
import { childCaptures } from "./read-page.ts";
import { asSnapshot, documentOrigins, documentUrls, stringAt, type Snapshot } from "./snapshot.ts";
import { mainDocumentOrigin } from "./text.ts";
import { field, numberField, stringField } from "./unknown.ts";
import type { SessionTab } from "../shared/types.ts";

const JPEG_QUALITY = 0.7;

interface Metrics extends Viewport {
  zoom: number | null;
}

interface Round {
  capture: Capture;
  urls: (string[] | null)[];
  origin: string;
}

class CaptureError extends Error {
  readonly code: ErrorCode;

  constructor(code: ErrorCode) {
    super(code);
    this.code = code;
  }
}

function fail(code: ErrorCode): never {
  throw new CaptureError(code);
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

function parseMetrics(value: unknown): Metrics {
  const viewport = field(value, "cssVisualViewport");
  const layout = field(value, "cssLayoutViewport");
  const pageX = numberField(viewport, "pageX");
  const pageY = numberField(viewport, "pageY");
  const layoutX = numberField(layout, "pageX");
  const layoutY = numberField(layout, "pageY");
  const clientWidth = numberField(viewport, "clientWidth");
  const clientHeight = numberField(viewport, "clientHeight");
  if (pageX === null || pageY === null || layoutX === null || layoutY === null || clientWidth === null || clientHeight === null) {
    return fail("CAPTURE_FAILED");
  }
  if (clientWidth <= 0 || clientHeight <= 0) {
    return fail("CAPTURE_FAILED");
  }
  return { pageX, pageY, layoutX, layoutY, clientWidth, clientHeight, zoom: numberField(viewport, "zoom") };
}

function sameMetrics(a: Metrics, b: Metrics): boolean {
  return (
    a.pageX === b.pageX &&
    a.pageY === b.pageY &&
    a.layoutX === b.layoutX &&
    a.layoutY === b.layoutY &&
    a.clientWidth === b.clientWidth &&
    a.clientHeight === b.clientHeight &&
    a.zoom === b.zoom
  );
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

async function capture(
  tabId: number,
  frames: FrameSessions,
  allowsFrame: (origin: string) => boolean,
  timeoutMs: number | undefined,
  act: boolean,
) {
  const tab: CdpTarget = { tabId };
  const run = async (method: Parameters<typeof sendCommand>[1], params: Record<string, unknown>): Promise<unknown> => {
    try {
      return await sendCommand(tab, method, params, timeoutMs);
    } catch (error) {
      return fail(error instanceof CdpTimeout ? "TIMEOUT" : "CAPTURE_FAILED");
    }
  };
  const round = async (): Promise<Round> => {
    const snapshot = await run("DOMSnapshot.captureSnapshot", SNAPSHOT_PARAMS);
    const origin = mainDocumentOrigin(snapshot);
    if (origin === null) {
      return fail("CAPTURE_FAILED");
    }
    return captureFrames(tabId, snapshot, origin, frames, act ? allowsFrame : null, timeoutMs);
  };
  try {
    await frames.arm(tabId, timeoutMs);
  } catch (error) {
    fail(error instanceof CdpTimeout ? "TIMEOUT" : "CAPTURE_FAILED");
  }
  const before = parseMetrics(await run("Page.getLayoutMetrics", {}));
  const first = await round();
  const shot = await run("Page.captureScreenshot", {
    format: "png",
    fromSurface: true,
    captureBeyondViewport: false,
    clip: { x: before.pageX, y: before.pageY, width: before.clientWidth, height: before.clientHeight, scale: 1 },
  });
  const second = await round();
  const after = parseMetrics(await run("Page.getLayoutMetrics", {}));
  if (!sameMetrics(before, after) || first.origin !== second.origin) {
    fail("CAPTURE_FAILED");
  }
  return { viewport: before, rounds: [first, second], png: pngBytes(shot), origin: first.origin };
}

async function captureFrames(
  tabId: number,
  snapshot: unknown,
  origin: string,
  frames: FrameSessions,
  allowsFrame: ((origin: string) => boolean) | null,
  timeoutMs: number | undefined,
): Promise<Round> {
  const children = await childCaptures(tabId, frames, timeoutMs);
  const layers = [
    { session: null, parent: null, snapshot },
    ...children.flatMap((c) => (c.target === null ? [] : [{ session: c.target.sessionId ?? null, parent: c.parent, snapshot: c.capture.snapshot }])),
  ];
  const targets = children.flatMap((c) => (c.target === null ? [] : [c.target]));
  const owners = allowsFrame === null ? [] : await frameOwners(tabId, layers, targets, origin, allowsFrame, timeoutMs);
  const urls = [
    ...layers.map((layer) => documentUrls(layer.snapshot)),
    ...children.flatMap((c) => (c.capture.url === null ? [] : [[c.capture.url]])),
  ];
  return {
    capture: { layers, owners },
    urls,
    origin,
  };
}

async function frameOwners(
  tabId: number,
  layers: { session: string | null; parent: string | null; snapshot: unknown }[],
  targets: CdpTarget[],
  origin: string,
  allowsFrame: (origin: string) => boolean,
  timeoutMs: number | undefined,
): Promise<FrameOwner[]> {
  const scope = new FrameScope(origin, await adFrames([{ tabId }, ...targets], timeoutMs), allowsFrame);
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
  const owners = await Promise.all(asks.map((ask) => frameOwner(tabId, ask.frame, ask.session, timeoutMs)));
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

async function redact(canvas: CanvasPort, png: Uint8Array, captures: Capture[], viewport: Viewport) {
  try {
    const image = await canvas.decode(png);
    const rects = maskRects(captures, viewport, image);
    image.paint(rects);
    const jpeg = await image.encodeJpeg(JPEG_QUALITY);
    if (!isJpeg(jpeg)) {
      return fail("REDACTION_FAILED");
    }
    return { jpeg, width: image.width, height: image.height, masked: rects.length };
  } catch {
    return fail("REDACTION_FAILED");
  }
}

export async function screenshot(
  tab: SessionTab,
  canvas: CanvasPort,
  frames: FrameSessions,
  allowsFrame: (origin: string) => boolean,
  isProtected: (url: string) => boolean,
  timeoutMs: number | undefined,
  act: boolean,
): Promise<OpResult> {
  try {
    if (!(await visible(tab.tabId))) {
      return fail("TAB_NOT_VISIBLE");
    }
    const shot = await capture(tab.tabId, frames, allowsFrame, timeoutMs, act);
    const urls = shot.rounds.flatMap((round) => round.urls);
    if (urls.some((u) => u === null)) {
      return fail("CAPTURE_FAILED");
    }
    if (urls.flatMap((u) => u ?? []).some(isProtected)) {
      return fail("USER_STEP");
    }
    if (!(await visible(tab.tabId))) {
      return fail("TAB_NOT_VISIBLE");
    }
    const image = await redact(
      canvas,
      shot.png,
      shot.rounds.map((round) => round.capture),
      shot.viewport,
    );
    return {
      result: {
        tab: tab.ref,
        origin: shot.origin,
        image: base64urlEncode(image.jpeg),
        width: image.width,
        height: image.height,
        masked: image.masked,
      },
      error: null,
    };
  } catch (error) {
    return failure(error instanceof CaptureError ? error.code : "INTERNAL");
  }
}

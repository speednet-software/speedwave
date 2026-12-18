import { base64urlEncode } from "./bytes.ts";
import type { CanvasPort } from "./canvas.ts";
import { CdpTimeout, sendCommand, SNAPSHOT_PARAMS } from "./debugger.ts";
import { maskRects, type Viewport } from "./mask.ts";
import { failure, isJpeg, type ErrorCode, type OpResult } from "./protocol.ts";
import { documentUrls } from "./snapshot.ts";
import { mainDocumentOrigin } from "./text.ts";
import { field, numberField, stringField } from "./unknown.ts";
import type { SessionTab } from "../shared/types.ts";

const JPEG_QUALITY = 0.7;

interface Metrics extends Viewport {
  zoom: number | null;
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
  const pageX = numberField(viewport, "pageX");
  const pageY = numberField(viewport, "pageY");
  const clientWidth = numberField(viewport, "clientWidth");
  const clientHeight = numberField(viewport, "clientHeight");
  if (pageX === null || pageY === null || clientWidth === null || clientHeight === null) {
    return fail("CAPTURE_FAILED");
  }
  if (clientWidth <= 0 || clientHeight <= 0) {
    return fail("CAPTURE_FAILED");
  }
  return { pageX, pageY, clientWidth, clientHeight, zoom: numberField(viewport, "zoom") };
}

function sameMetrics(a: Metrics, b: Metrics): boolean {
  return (
    a.pageX === b.pageX &&
    a.pageY === b.pageY &&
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

async function capture(tabId: number, timeoutMs: number | undefined) {
  const target = { tabId };
  const run = async (method: Parameters<typeof sendCommand>[1], params: Record<string, unknown>): Promise<unknown> => {
    try {
      return await sendCommand(target, method, params, timeoutMs);
    } catch (error) {
      return fail(error instanceof CdpTimeout ? "TIMEOUT" : "CAPTURE_FAILED");
    }
  };
  const before = parseMetrics(await run("Page.getLayoutMetrics", {}));
  const first = await run("DOMSnapshot.captureSnapshot", SNAPSHOT_PARAMS);
  const shot = await run("Page.captureScreenshot", {
    format: "png",
    fromSurface: true,
    captureBeyondViewport: false,
    clip: { x: before.pageX, y: before.pageY, width: before.clientWidth, height: before.clientHeight, scale: 1 },
  });
  const second = await run("DOMSnapshot.captureSnapshot", SNAPSHOT_PARAMS);
  const after = parseMetrics(await run("Page.getLayoutMetrics", {}));
  if (!sameMetrics(before, after)) {
    fail("CAPTURE_FAILED");
  }
  const origin = mainDocumentOrigin(first);
  if (origin === null || mainDocumentOrigin(second) !== origin) {
    fail("CAPTURE_FAILED");
  }
  return { viewport: before, snapshots: [first, second], png: pngBytes(shot), origin };
}

async function redact(canvas: CanvasPort, png: Uint8Array, snapshots: unknown[], viewport: Viewport) {
  try {
    const image = await canvas.decode(png);
    const rects = maskRects(snapshots, viewport, image);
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
  isProtected: (url: string) => boolean,
  timeoutMs: number | undefined,
): Promise<OpResult> {
  try {
    if (!(await visible(tab.tabId))) {
      return fail("TAB_NOT_VISIBLE");
    }
    const shot = await capture(tab.tabId, timeoutMs);
    const urls = shot.snapshots.map(documentUrls);
    if (urls.some((u) => u === null)) {
      return fail("CAPTURE_FAILED");
    }
    if (urls.flatMap((u) => u ?? []).some(isProtected)) {
      return fail("USER_STEP");
    }
    if (!(await visible(tab.tabId))) {
      return fail("TAB_NOT_VISIBLE");
    }
    const image = await redact(canvas, shot.png, shot.snapshots, shot.viewport);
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

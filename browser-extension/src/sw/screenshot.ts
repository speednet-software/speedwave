import { base64urlEncode } from "./bytes.ts";
import type { CanvasPort } from "./canvas.ts";
import { CdpTimeout, sendCommand } from "./debugger.ts";
import { maskRects, type Viewport } from "./mask.ts";
import { webOrigin } from "./origin.ts";
import type { Bodies, ErrorCode } from "./protocol.ts";
import type { SessionTab } from "../shared/types.ts";

type OpResult = Bodies["op.result"];

const SNAPSHOT_PARAMS = { computedStyles: [] };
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

function number(value: unknown, key: string): number | null {
  const field = typeof value === "object" && value !== null ? (value as Record<string, unknown>)[key] : undefined;
  return typeof field === "number" && Number.isFinite(field) ? field : null;
}

function parseMetrics(value: unknown): Metrics {
  const viewport = typeof value === "object" && value !== null ? (value as Record<string, unknown>)["cssVisualViewport"] : null;
  const pageX = number(viewport, "pageX");
  const pageY = number(viewport, "pageY");
  const clientWidth = number(viewport, "clientWidth");
  const clientHeight = number(viewport, "clientHeight");
  if (pageX === null || pageY === null || clientWidth === null || clientHeight === null) {
    return fail("CAPTURE_FAILED");
  }
  if (clientWidth <= 0 || clientHeight <= 0) {
    return fail("CAPTURE_FAILED");
  }
  return { pageX, pageY, clientWidth, clientHeight, zoom: number(viewport, "zoom") };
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

function mainOrigin(snapshot: unknown): string | null {
  const record = snapshot as { strings?: unknown; documents?: unknown } | null;
  const main = Array.isArray(record?.documents) ? (record.documents[0] as { documentURL?: unknown } | undefined) : undefined;
  const url = Array.isArray(record?.strings) && typeof main?.documentURL === "number" ? record.strings[main.documentURL] : null;
  return typeof url === "string" ? webOrigin(url) : null;
}

function pngBytes(value: unknown): Uint8Array {
  const data = typeof value === "object" && value !== null ? (value as Record<string, unknown>)["data"] : undefined;
  if (typeof data !== "string") {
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
  const origin = mainOrigin(first);
  if (origin === null || mainOrigin(second) !== origin) {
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
    if (jpeg[0] !== 0xff || jpeg[1] !== 0xd8 || jpeg[2] !== 0xff) {
      return fail("REDACTION_FAILED");
    }
    return { jpeg, width: image.width, height: image.height, masked: rects.length };
  } catch {
    return fail("REDACTION_FAILED");
  }
}

export async function screenshot(tab: SessionTab, canvas: CanvasPort, timeoutMs: number | undefined): Promise<OpResult> {
  try {
    if (!(await visible(tab.tabId))) {
      return fail("TAB_NOT_VISIBLE");
    }
    const shot = await capture(tab.tabId, timeoutMs);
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
    return { result: null, error: error instanceof CaptureError ? error.code : "INTERNAL" };
  }
}

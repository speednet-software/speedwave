import type { FrameBox, Viewport } from "./mask.ts";
import { field, numberField } from "./unknown.ts";

export interface Metrics extends Viewport {
  zoom: number | null;
}

export interface ShotPage {
  origin: string;
  url: string;
  loader: string | null;
}

export interface ScreenFrame {
  width: number;
  height: number;
  metrics: Metrics;
  page: ShotPage;
  frames: readonly FrameBox[];
}

let held: { session: string; tabs: Map<string, ScreenFrame> } | null = null;

export function rememberFrame(session: string, tab: string, frame: ScreenFrame): void {
  if (held?.session !== session) {
    held = { session, tabs: new Map() };
  }
  held.tabs.set(tab, frame);
}

export function heldFrame(session: string, tab: string): ScreenFrame | null {
  return held?.session === session ? (held.tabs.get(tab) ?? null) : null;
}

export function currentFrame(session: string, tab: string, metrics: Metrics, page: ShotPage): ScreenFrame | null {
  const frame = heldFrame(session, tab);
  const valid = frame !== null && sameMetrics(frame.metrics, metrics) && samePage(frame.page, page);
  if (frame !== null && !valid) {
    forgetFrame(session, tab);
  }
  return valid ? frame : null;
}

export function forgetFrame(session: string, tab: string): void {
  if (held?.session === session) {
    held.tabs.delete(tab);
  }
}

export function forgetFrames(): void {
  held = null;
}

export function viewPoint(frame: ScreenFrame, x: number, y: number): { x: number; y: number } | null {
  const inside = x >= 0 && y >= 0 && x <= frame.width && y <= frame.height;
  return inside ? { x: (x * frame.metrics.clientWidth) / frame.width, y: (y * frame.metrics.clientHeight) / frame.height } : null;
}

export function layoutMetrics(value: unknown): Metrics | null {
  const viewport = field(value, "cssVisualViewport");
  const layout = field(value, "cssLayoutViewport");
  const pageX = numberField(viewport, "pageX");
  const pageY = numberField(viewport, "pageY");
  const layoutX = numberField(layout, "pageX");
  const layoutY = numberField(layout, "pageY");
  const clientWidth = numberField(viewport, "clientWidth");
  const clientHeight = numberField(viewport, "clientHeight");
  const complete = pageX !== null && pageY !== null && layoutX !== null && layoutY !== null && clientWidth !== null && clientHeight !== null;
  return complete && clientWidth > 0 && clientHeight > 0
    ? { pageX, pageY, layoutX, layoutY, clientWidth, clientHeight, zoom: numberField(viewport, "zoom") }
    : null;
}

export function samePage(a: ShotPage, b: ShotPage): boolean {
  return a.origin === b.origin && a.url === b.url && a.loader === b.loader;
}

export function sameMetrics(a: Metrics, b: Metrics): boolean {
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

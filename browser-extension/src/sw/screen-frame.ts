import { sendCommand, type CdpTarget } from "./debugger.ts";
import { sameNode, type FrameBox, type NodeRef, type Rect, type Viewport } from "./mask.ts";
import type { ScreenPoint } from "./protocol.ts";
import { documentUrls } from "./snapshot.ts";
import { mainDocumentOrigin } from "./text.ts";
import { field, numberField, stringField } from "./unknown.ts";

export interface Metrics extends Viewport {
  zoom: number | null;
  scale: number;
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
  owners: readonly NodeRef[];
  masked: readonly Rect[];
}

interface View {
  metrics: Metrics;
  page: ShotPage;
}

export interface PlacedPoint {
  x: number;
  y: number;
  masked: boolean;
  documentOrigin: string | null;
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
  const valid = frame !== null && shows(frame, { metrics, page });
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

export async function measureView(tab: CdpTarget, snapshot: unknown, timeoutMs: number | undefined): Promise<View | null> {
  const metrics = layoutMetrics(await sendCommand(tab, "Page.getLayoutMetrics", {}, timeoutMs));
  const page = shotPage(snapshot, await sendCommand(tab, "Page.getFrameTree", {}, timeoutMs));
  return metrics === null || page === null ? null : { metrics, page };
}

export function placeOnView(frame: ScreenFrame, view: View | null, coordinate: ScreenPoint): PlacedPoint | null {
  return view !== null && !pinched(view.metrics) && shows(frame, view) ? placePoint(frame, coordinate) : null;
}

export function onSite(point: PlacedPoint, sites: readonly string[]): boolean {
  return !point.masked && point.documentOrigin !== null && sites.includes(point.documentOrigin);
}

export function pinched(metrics: Metrics): boolean {
  return metrics.scale !== 1;
}

export function ownedFrame(frame: ScreenFrame, owner: NodeRef, point: { x: number; y: number }): FrameBox | null {
  const owns = (box: FrameBox): boolean => sameNode(box.owner, owner) && box.session !== owner.session && holds(box.content, point);
  return frame.frames.find(owns) ?? null;
}

export function showsOwner(frame: ScreenFrame, owner: NodeRef): boolean {
  return frame.owners.some((shown) => sameNode(shown, owner));
}

export function shotPage(snapshot: unknown, tree: unknown): ShotPage | null {
  const origin = mainDocumentOrigin(snapshot);
  return origin === null ? null : { origin, url: documentUrls(snapshot)?.[0] ?? "", loader: mainLoader(tree) };
}

export function mainLoader(tree: unknown): string | null {
  return stringField(field(field(tree, "frameTree"), "frame"), "loaderId");
}

export function viewPoint(frame: ScreenFrame, x: number, y: number): { x: number; y: number } | null {
  const inside = x >= 0 && y >= 0 && x <= frame.width && y <= frame.height;
  return inside ? { x: (x * frame.metrics.clientWidth) / frame.width, y: (y * frame.metrics.clientHeight) / frame.height } : null;
}

export function layoutMetrics(value: unknown): Metrics | null {
  const viewport = field(value, "cssVisualViewport");
  const layout = field(value, "cssLayoutViewport");
  const deviceWidth = numberField(field(value, "layoutViewport"), "clientWidth");
  const layoutWidth = numberField(layout, "clientWidth");
  const pageX = numberField(viewport, "pageX");
  const pageY = numberField(viewport, "pageY");
  const layoutX = numberField(layout, "pageX");
  const layoutY = numberField(layout, "pageY");
  const clientWidth = numberField(viewport, "clientWidth");
  const clientHeight = numberField(viewport, "clientHeight");
  const scale = numberField(viewport, "scale");
  const complete =
    pageX !== null &&
    pageY !== null &&
    layoutX !== null &&
    layoutY !== null &&
    clientWidth !== null &&
    clientHeight !== null &&
    scale !== null &&
    deviceWidth !== null &&
    layoutWidth !== null;
  return complete && clientWidth > 0 && clientHeight > 0 && deviceWidth > 0 && layoutWidth > 0
    ? { pageX, pageY, layoutX, layoutY, clientWidth, clientHeight, zoom: numberField(viewport, "zoom"), scale, pixelRatio: deviceWidth / layoutWidth }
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
    a.zoom === b.zoom &&
    a.scale === b.scale &&
    a.pixelRatio === b.pixelRatio
  );
}

function shows(frame: ScreenFrame, view: View): boolean {
  return sameMetrics(frame.metrics, view.metrics) && samePage(frame.page, view.page);
}

function placePoint(frame: ScreenFrame, [x, y]: ScreenPoint): PlacedPoint | null {
  const view = x < frame.width && y < frame.height ? viewPoint(frame, x, y) : null;
  const holder = view === null ? undefined : frame.frames.filter((box) => holds(box.content, view)).sort((a, b) => area(a.content) - area(b.content))[0];
  return view === null
    ? null
    : { ...view, masked: frame.masked.some((rect) => holds(rect, view)), documentOrigin: holder === undefined ? frame.page.origin : holder.urlOrigin };
}

function holds(rect: Rect, point: { x: number; y: number }): boolean {
  return point.x >= rect.x && point.y >= rect.y && point.x < rect.x + rect.width && point.y < rect.y + rect.height;
}

function area(rect: Rect): number {
  return rect.width * rect.height;
}

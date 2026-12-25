import { FIELD_TAGS, paintedFields, passwordInputs } from "./form-fields.ts";
import { asSnapshot, documentOrigins, frameOwnerIds, numbers, ownOrigin, stringAt } from "./snapshot.ts";
import { field, numberField } from "./unknown.ts";

const MASKED_ELEMENTS = new Set(["INPUT", "TEXTAREA", "SELECT", "CANVAS", "IFRAME", "FRAME", "OBJECT", "EMBED", "FENCEDFRAME"]);
const FRAME_ELEMENTS = new Set(["IFRAME", "FRAME"]);
const MASK_MARGIN = 4;
const BOX_TOLERANCE = 1;
const CANVAS_SHARE = 0.25;
const QUAD_NUMBERS = 8;

export interface Rect {
  x: number;
  y: number;
  width: number;
  height: number;
}

export interface Viewport {
  pageX: number;
  pageY: number;
  layoutX: number;
  layoutY: number;
  clientWidth: number;
  clientHeight: number;
  pixelRatio: number;
}

export interface NodeRef {
  session: string | null;
  node: number;
}

export interface FrameBox {
  frame: string;
  session: string | null;
  owner: NodeRef;
  ownerQuad: readonly number[];
  origin: string | null;
  urlOrigin: string | null;
  content: Rect;
}

interface Layer {
  session: string | null;
  frame: string | null;
  snapshot: unknown;
}

export interface FrameOwner extends NodeRef {
  frame: string;
  box: unknown;
}

export interface Capture {
  layers: readonly Layer[];
  owners: readonly FrameOwner[];
  passwords: readonly string[];
}

interface Edges {
  left: number;
  top: number;
  right: number;
  bottom: number;
}

interface Shift {
  x: number;
  y: number;
}

interface MaskedNode {
  name: string;
  backendId: number;
  edges: Edges;
  kept: boolean;
}

interface Doc {
  session: string | null;
  root: boolean;
  frame: string;
  origin: string | null;
  urlOrigin: string | null;
  scroll: Shift | null;
  read: () => MaskedNode[];
}

interface Placed {
  shift: Shift;
  nodes: MaskedNode[];
  content: Edges | null;
  owner: NodeRef | null;
  ownerQuad: number[];
}

export function maskRects(
  captures: readonly Capture[],
  viewport: Viewport,
  image: { width: number; height: number },
  revealed: ReadonlySet<string> = new Set(),
): Rect[] {
  const scaleX = image.width / viewport.clientWidth;
  const scaleY = image.height / viewport.clientHeight;
  const rects: Rect[] = [];
  const seen = new Set<string>();
  for (const edges of captures.flatMap((capture) => maskedEdges(capture, viewport, revealed))) {
    const left = Math.max(0, Math.floor((edges.left - viewport.pageX - MASK_MARGIN) * scaleX));
    const top = Math.max(0, Math.floor((edges.top - viewport.pageY - MASK_MARGIN) * scaleY));
    const right = Math.min(image.width, Math.ceil((edges.right - viewport.pageX + MASK_MARGIN) * scaleX));
    const bottom = Math.min(image.height, Math.ceil((edges.bottom - viewport.pageY + MASK_MARGIN) * scaleY));
    const key = `${left},${top},${right},${bottom}`;
    if (right > left && bottom > top && !seen.has(key)) {
      seen.add(key);
      rects.push({ x: left, y: top, width: right - left, height: bottom - top });
    }
  }
  return rects;
}

export function openFrames(capture: Capture, viewport: Viewport): FrameBox[] {
  return [...placeDocuments(capture, viewport).placed].flatMap(([doc, { content, owner, ownerQuad }]) =>
    content === null || owner === null
      ? []
      : [
          {
            frame: doc.frame,
            session: doc.session,
            owner,
            ownerQuad,
            origin: doc.origin,
            urlOrigin: doc.urlOrigin,
            content: {
              x: content.left - viewport.pageX,
              y: content.top - viewport.pageY,
              width: content.right - content.left,
              height: content.bottom - content.top,
            },
          },
        ],
  );
}

export function sameNode(a: NodeRef, b: NodeRef): boolean {
  return a.session === b.session && a.node === b.node;
}

export function ownerInPlace(box: FrameBox, model: unknown): boolean {
  const quad = contentQuad(model);
  return quad.length === QUAD_NUMBERS && quad.length === box.ownerQuad.length && quad.every((value, i) => value === box.ownerQuad[i]);
}

export function shownOwners(capture: Capture): NodeRef[] {
  return capture.layers.flatMap((layer) => {
    try {
      return frameOwnerIds(asSnapshot(layer.snapshot)).map((node) => ({ session: layer.session, node }));
    } catch {
      return [];
    }
  });
}

export function shownPasswords(capture: Capture): string[] {
  return capture.layers.flatMap((layer) => {
    let keys: string[] = [];
    try {
      const { strings, documents } = asSnapshot(layer.snapshot);
      keys = documents.flatMap((doc) => passwordInputs(doc, strings, layer.frame));
    } catch {
      keys = [];
    }
    return keys;
  });
}

export function canvasSites(capture: Capture, viewport: Viewport, revealed: ReadonlySet<string>, allows: (origin: string) => boolean): string[] {
  const areas = new Map<string, number>();
  for (const [doc, { shift, nodes }] of placeDocuments(capture, viewport).placed) {
    const origin = doc.urlOrigin;
    if (origin !== null && !revealed.has(origin) && allows(origin)) {
      const area = nodes.filter((node) => node.name === "CANVAS").reduce((sum, node) => sum + visibleArea(moved(node.edges, shift), viewport), 0);
      areas.set(origin, (areas.get(origin) ?? 0) + area);
    }
  }
  const least = CANVAS_SHARE * viewport.clientWidth * viewport.clientHeight;
  return [...areas].filter(([, area]) => area >= least).map(([origin]) => origin);
}

function maskedEdges(capture: Capture, viewport: Viewport, revealed: ReadonlySet<string>): Edges[] {
  const { placed, open } = placeDocuments(capture, viewport);
  const edges: Edges[] = [];
  for (const [doc, { shift, nodes }] of placed) {
    const flagged = doc.urlOrigin !== null && revealed.has(doc.urlOrigin);
    for (const node of nodes) {
      const shown =
        (flagged && (node.name === "CANVAS" || (FIELD_TAGS.has(node.name) && !node.kept))) ||
        (FRAME_ELEMENTS.has(node.name) && open.has(`${doc.session ?? ""}:${node.backendId}`));
      if (!shown) {
        edges.push(moved(node.edges, shift));
      }
    }
  }
  return edges;
}

function visibleArea(edges: Edges, viewport: Viewport): number {
  const width = Math.min(edges.right - viewport.pageX, viewport.clientWidth) - Math.max(edges.left - viewport.pageX, 0);
  const height = Math.min(edges.bottom - viewport.pageY, viewport.clientHeight) - Math.max(edges.top - viewport.pageY, 0);
  return Math.max(0, width) * Math.max(0, height);
}

function placeDocuments(capture: Capture, viewport: Viewport): { placed: Map<Doc, Placed>; open: Set<string> } {
  const [main, ...docs] = documents(capture, viewport.pixelRatio);
  if (main === undefined || main.session !== null || !main.root) {
    throw new Error("unexpected DOMSnapshot shape");
  }
  const placed = new Map<Doc, Placed>([[main, { shift: { x: 0, y: 0 }, nodes: main.read(), content: null, owner: null, ownerQuad: [] }]]);
  const views = new Map<string | null, Shift>([[null, { x: viewport.layoutX, y: viewport.layoutY }]]);
  const open = new Set<string>();
  for (let changed = true; changed; ) {
    changed = false;
    for (const doc of docs) {
      const owner = placed.has(doc) ? undefined : capture.owners.find((o) => o.frame === doc.frame && doc.frame !== "");
      const place = owner === undefined ? null : placeFrame(doc, owner, placed, views);
      if (owner !== undefined && place !== null) {
        placed.set(doc, place.placed);
        if (doc.root && doc.session !== null) {
          views.set(doc.session, place.view);
        }
        open.add(`${owner.session ?? ""}:${owner.node}`);
        changed = true;
      }
    }
  }
  return { placed, open };
}

function documents(capture: Capture, pixelRatio: number): Doc[] {
  const { layers, passwords } = capture;
  const children = layers.filter((layer) => layer.session !== null);
  return [
    ...layers.filter((layer) => layer.session === null).flatMap((layer) => layerDocs(layer, pixelRatio, passwords)),
    ...children.flatMap((layer) => {
      try {
        return layerDocs(layer, pixelRatio, passwords);
      } catch {
        return [];
      }
    }),
  ];
}

function layerDocs(layer: Layer, pixelRatio: number, passwords: readonly string[]): Doc[] {
  const snapshot = asSnapshot(layer.snapshot);
  const { strings, documents } = snapshot;
  const origins = documentOrigins(snapshot);
  return documents.map((doc, index) => {
    const scrollX = numberField(doc, "scrollOffsetX");
    const scrollY = numberField(doc, "scrollOffsetY");
    return {
      session: layer.session,
      root: index === 0,
      frame: stringAt(strings, field(doc, "frameId")),
      origin: origins[index] ?? null,
      urlOrigin: ownOrigin(snapshot, index),
      scroll: scrollX === null || scrollY === null ? null : { x: scrollX / pixelRatio, y: scrollY / pixelRatio },
      read: () => maskedNodes(doc, strings, pixelRatio, keptPainted(doc, strings, layer.frame, passwords)),
    };
  });
}

function keptPainted(doc: unknown, strings: string[], frame: string | null, passwords: readonly string[]): (index: number) => boolean {
  let kept: (index: number) => boolean = () => true;
  try {
    kept = paintedFields(doc, strings, frame, passwords);
  } catch {
    kept = () => true;
  }
  return kept;
}

function maskedNodes(doc: unknown, strings: string[], pixelRatio: number, kept: (index: number) => boolean): MaskedNode[] {
  const nodes = field(doc, "nodes");
  const nodeName = field(nodes, "nodeName");
  const backendIds = numbers(field(nodes, "backendNodeId"));
  const layout = field(doc, "layout");
  const nodeIndex = field(layout, "nodeIndex");
  const bounds = field(layout, "bounds");
  if (!Array.isArray(nodeName) || !Array.isArray(nodeIndex) || !Array.isArray(bounds)) {
    throw new Error("unexpected DOMSnapshot shape");
  }
  const byNode = new Map<number, MaskedNode>();
  nodeIndex.forEach((node: unknown, i) => {
    const name = typeof node === "number" ? strings[nodeName[node] as number]?.toUpperCase() : undefined;
    const box: unknown = bounds[i];
    if (name === undefined || !MASKED_ELEMENTS.has(name) || !Array.isArray(box)) {
      return;
    }
    const [x, y, width, height] = cssBounds(box, pixelRatio);
    const known = byNode.get(node as number)?.edges;
    byNode.set(node as number, {
      name,
      backendId: backendIds[node as number] ?? -1,
      kept: FIELD_TAGS.has(name) && kept(node as number),
      edges: {
        left: Math.min(known?.left ?? x, x),
        top: Math.min(known?.top ?? y, y),
        right: Math.max(known?.right ?? x + width, x + width),
        bottom: Math.max(known?.bottom ?? y + height, y + height),
      },
    });
  });
  return [...byNode.values()];
}

function cssBounds(box: unknown[], pixelRatio: number): [number, number, number, number] {
  const [x, y, width, height, ...rest] = numbers(box).map((side) => side / pixelRatio);
  if (x === undefined || y === undefined || width === undefined || height === undefined || rest.length > 0) {
    throw new Error("unexpected layout bounds");
  }
  return [x, y, width, height];
}

function placeFrame(doc: Doc, owner: FrameOwner, placed: Map<Doc, Placed>, views: Map<string | null, Shift>): { placed: Placed; view: Shift } | null {
  const view = views.get(owner.session);
  const parent = [...placed]
    .filter(([d]) => d.session === owner.session)
    .flatMap(([d, p]) => p.nodes.filter((n) => n.backendId === owner.node).map((node) => ({ doc: d, node, shift: p.shift })))[0];
  const model = boxModel(owner.box);
  if (view === undefined || parent === undefined || !FRAME_ELEMENTS.has(parent.node.name) || model === null || doc.scroll === null) {
    return null;
  }
  const underPage = parent.doc.session === null && parent.doc.root;
  if (!underPage && (doc.origin === null || doc.origin !== parent.doc.origin)) {
    return null;
  }
  const border = moved(model.border, view);
  const expected = moved(parent.node.edges, parent.shift);
  const sameBox =
    near(border.left, expected.left) &&
    near(border.top, expected.top) &&
    near(border.right, expected.right) &&
    near(border.bottom, expected.bottom) &&
    near(border.right - border.left, model.width) &&
    near(border.bottom - border.top, model.height);
  if (!sameBox) {
    return null;
  }
  let nodes: MaskedNode[];
  try {
    nodes = doc.read();
  } catch {
    return null;
  }
  const content = moved(model.content, view);
  const origin = { x: content.left, y: content.top };
  const shift = { x: origin.x - doc.scroll.x, y: origin.y - doc.scroll.y };
  return {
    placed: { shift, nodes, content, owner: { session: owner.session, node: owner.node }, ownerQuad: contentQuad(owner.box) },
    view: origin,
  };
}

function boxModel(value: unknown): { border: Edges; content: Edges; width: number; height: number } | null {
  const model = field(value, "model");
  const border = alignedQuad(field(model, "border"));
  const content = alignedQuad(field(model, "content"));
  const width = numberField(model, "width");
  const height = numberField(model, "height");
  return border === null || content === null || width === null || height === null ? null : { border, content, width, height };
}

function contentQuad(box: unknown): number[] {
  return numbers(field(field(box, "model"), "content"));
}

function alignedQuad(value: unknown): Edges | null {
  const quad = numbers(value);
  if (quad.length !== 8) {
    return null;
  }
  const [x1, y1, x2, y2, x3, y3, x4, y4] = quad as [number, number, number, number, number, number, number, number];
  const aligned = near(x1, x4) && near(x2, x3) && near(y1, y2) && near(y3, y4) && x2 > x1 && y4 > y1;
  return aligned ? { left: Math.min(x1, x4), top: Math.min(y1, y2), right: Math.max(x2, x3), bottom: Math.max(y3, y4) } : null;
}

function near(a: number, b: number): boolean {
  return Math.abs(a - b) <= BOX_TOLERANCE;
}

function moved(edges: Edges, by: Shift): Edges {
  return { left: edges.left + by.x, top: edges.top + by.y, right: edges.right + by.x, bottom: edges.bottom + by.y };
}

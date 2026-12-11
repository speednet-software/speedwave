export const MASKED_ELEMENTS = new Set(["INPUT", "TEXTAREA", "SELECT", "IFRAME", "FRAME", "OBJECT", "EMBED"]);
export const MASK_MARGIN = 4;

export interface Rect {
  x: number;
  y: number;
  width: number;
  height: number;
}

export interface Viewport {
  pageX: number;
  pageY: number;
  clientWidth: number;
  clientHeight: number;
}

interface Edges {
  left: number;
  top: number;
  right: number;
  bottom: number;
}

function field(value: unknown, key: string): unknown {
  return typeof value === "object" && value !== null ? (value as Record<string, unknown>)[key] : undefined;
}

function maskedEdges(snapshot: unknown): Edges[] {
  const strings = field(snapshot, "strings");
  const documents = field(snapshot, "documents");
  const main: unknown = Array.isArray(documents) ? documents[0] : undefined;
  if (!Array.isArray(strings) || main === undefined) {
    throw new Error("unexpected DOMSnapshot shape");
  }
  const nodeName = field(field(main, "nodes"), "nodeName");
  const layout = field(main, "layout");
  const nodeIndex = field(layout, "nodeIndex");
  const bounds = field(layout, "bounds");
  if (!Array.isArray(nodeName) || !Array.isArray(nodeIndex) || !Array.isArray(bounds)) {
    throw new Error("unexpected DOMSnapshot shape");
  }
  const byNode = new Map<number, Edges>();
  nodeIndex.forEach((node: unknown, i) => {
    const name = typeof node === "number" ? strings[nodeName[node] as number] : undefined;
    const box: unknown = bounds[i];
    if (typeof name !== "string" || !MASKED_ELEMENTS.has(name.toUpperCase()) || !Array.isArray(box)) {
      return;
    }
    const [x, y, width, height] = box as unknown[];
    if (typeof x !== "number" || typeof y !== "number" || typeof width !== "number" || typeof height !== "number") {
      throw new Error("unexpected layout bounds");
    }
    const known = byNode.get(node as number);
    byNode.set(node as number, {
      left: Math.min(known?.left ?? x, x),
      top: Math.min(known?.top ?? y, y),
      right: Math.max(known?.right ?? x + width, x + width),
      bottom: Math.max(known?.bottom ?? y + height, y + height),
    });
  });
  return [...byNode.values()];
}

export function maskRects(
  snapshots: readonly unknown[],
  viewport: Viewport,
  image: { width: number; height: number },
): Rect[] {
  const scaleX = image.width / viewport.clientWidth;
  const scaleY = image.height / viewport.clientHeight;
  const rects: Rect[] = [];
  const seen = new Set<string>();
  for (const edges of snapshots.flatMap(maskedEdges)) {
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

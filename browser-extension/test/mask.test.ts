import assert from "node:assert/strict";
import { test } from "node:test";
import { maskRects } from "../src/sw/mask.ts";

type Box = [number, number, number, number];

function snapshot(nodes: [string, Box[]][], extraDocument = false): unknown {
  const strings = ["https://example.com/", "#document"];
  const index = (value: string): number => {
    const at = strings.indexOf(value);
    return at === -1 ? strings.push(value) - 1 : at;
  };
  const nodeName = [1, ...nodes.map(([name]) => index(name))];
  const layoutIndex: number[] = [];
  const bounds: Box[] = [];
  nodes.forEach(([, boxes], i) => {
    for (const box of boxes) {
      layoutIndex.push(i + 1);
      bounds.push(box);
    }
  });
  const main = {
    documentURL: 0,
    nodes: { parentIndex: [-1, ...nodes.map(() => 0)], nodeType: [9, ...nodes.map(() => 1)], nodeName },
    layout: { nodeIndex: layoutIndex, bounds },
  };
  const other = { documentURL: 0, nodes: { nodeName: [index("INPUT")] }, layout: { nodeIndex: [0], bounds: [[0, 0, 50, 50]] } };
  return { strings, documents: extraDocument ? [main, other] : [main] };
}

const VIEW = { pageX: 0, pageY: 0, clientWidth: 400, clientHeight: 300 };
const IMAGE = { width: 400, height: 300 };

test("form fields and embedded frames of the main document are painted with a 4 px margin", () => {
  const s = snapshot([
    ["INPUT", [[10, 20, 100, 30]]],
    ["DIV", [[0, 0, 400, 300]]],
    ["textarea", [[50, 100, 10, 10]]],
    ["IFRAME", [[200, 200, 100, 50]]],
  ]);
  assert.deepEqual(maskRects([s], VIEW, IMAGE), [
    { x: 6, y: 16, width: 108, height: 38 },
    { x: 46, y: 96, width: 18, height: 18 },
    { x: 196, y: 196, width: 108, height: 58 },
  ]);
});

test("every masked element name counts; other documents of the snapshot do not", () => {
  const names = ["INPUT", "TEXTAREA", "SELECT", "IFRAME", "FRAME", "OBJECT", "EMBED"];
  const s = snapshot(names.map((name, i): [string, Box[]] => [name, [[i * 50, 0, 10, 10]]]), true);
  assert.equal(maskRects([s], VIEW, IMAGE).length, names.length);
});

test("rectangles move by the scroll offset, scale to the image and take the union of a node's boxes", () => {
  const s = snapshot([["INPUT", [[10, 520, 20, 10], [40, 525, 20, 10]]]]);
  const scrolled = { ...VIEW, pageY: 500 };
  assert.deepEqual(maskRects([s], scrolled, IMAGE), [{ x: 6, y: 16, width: 58, height: 23 }]);
  assert.deepEqual(maskRects([s], scrolled, { width: 800, height: 600 }), [{ x: 12, y: 32, width: 116, height: 46 }]);
});

test("rectangles are clipped to the image and dropped when nothing is left", () => {
  const s = snapshot([
    ["INPUT", [[-50, -50, 60, 60]]],
    ["INPUT", [[390, 290, 100, 100]]],
    ["INPUT", [[1000, 1000, 10, 10]]],
    ["INPUT", [[0, -100, 10, 10]]],
  ]);
  assert.deepEqual(maskRects([s], VIEW, IMAGE), [
    { x: 0, y: 0, width: 14, height: 14 },
    { x: 386, y: 286, width: 14, height: 14 },
  ]);
});

test("both snapshots contribute, so a field that moved is painted at both places; equal rectangles count once", () => {
  const before = snapshot([["INPUT", [[10, 10, 10, 10]]]]);
  const after = snapshot([["INPUT", [[10, 60, 10, 10]]]]);
  assert.deepEqual(maskRects([before, after], VIEW, IMAGE), [
    { x: 6, y: 6, width: 18, height: 18 },
    { x: 6, y: 56, width: 18, height: 18 },
  ]);
  assert.equal(maskRects([before, before], VIEW, IMAGE).length, 1);
});

test("fractional bounds round outwards", () => {
  const s = snapshot([["INPUT", [[10.5, 10.5, 10.2, 10.2]]]]);
  assert.deepEqual(maskRects([s], VIEW, IMAGE), [{ x: 6, y: 6, width: 19, height: 19 }]);
});

test("a snapshot of an unexpected shape throws", () => {
  assert.throws(() => maskRects([{ documents: [] }], VIEW, IMAGE));
  assert.throws(() => maskRects([{ strings: [], documents: "x" }], VIEW, IMAGE));
});

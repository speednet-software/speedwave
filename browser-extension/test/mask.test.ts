import assert from "node:assert/strict";
import { test } from "node:test";
import { canvasSites, maskRects, ownerInPlace, type Capture, type FrameBox } from "../src/sw/mask.ts";
import { domSnapshot, type DomNode } from "./support/dom.ts";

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

const VIEW = { pageX: 0, pageY: 0, layoutX: 0, layoutY: 0, clientWidth: 400, clientHeight: 300, pixelRatio: 1 };
const IMAGE = { width: 400, height: 300 };

function tab(...snapshots: unknown[]): Capture[] {
  return snapshots.map((snapshot) => ({ layers: [{ session: null, frame: null, snapshot }], owners: [], passwords: [] }));
}

test("form fields and embedded frames of the main document are painted with a 4 px margin", () => {
  const s = snapshot([
    ["INPUT", [[10, 20, 100, 30]]],
    ["DIV", [[0, 0, 400, 300]]],
    ["textarea", [[50, 100, 10, 10]]],
    ["IFRAME", [[200, 200, 100, 50]]],
  ]);
  assert.deepEqual(maskRects(tab(s), VIEW, IMAGE), [
    { x: 6, y: 16, width: 108, height: 38 },
    { x: 46, y: 96, width: 18, height: 18 },
    { x: 196, y: 196, width: 108, height: 58 },
  ]);
});

test("every masked element name counts; other documents of the snapshot do not", () => {
  const names = ["INPUT", "TEXTAREA", "SELECT", "IFRAME", "FRAME", "OBJECT", "EMBED", "CANVAS", "FENCEDFRAME"];
  const s = snapshot(names.map((name, i): [string, Box[]] => [name, [[i * 40, 0, 10, 10]]]), true);
  assert.equal(maskRects(tab(s), VIEW, IMAGE).length, names.length);
});

test("rectangles move by the scroll offset, scale to the image and take the union of a node's boxes", () => {
  const s = snapshot([["INPUT", [[10, 520, 20, 10], [40, 525, 20, 10]]]]);
  const scrolled = { ...VIEW, pageY: 500 };
  assert.deepEqual(maskRects(tab(s), scrolled, IMAGE), [{ x: 6, y: 16, width: 58, height: 23 }]);
  assert.deepEqual(maskRects(tab(s), scrolled, { width: 800, height: 600 }), [{ x: 12, y: 32, width: 116, height: 46 }]);
});

test("rectangles are clipped to the image and dropped when nothing is left", () => {
  const s = snapshot([
    ["INPUT", [[-50, -50, 60, 60]]],
    ["INPUT", [[390, 290, 100, 100]]],
    ["INPUT", [[1000, 1000, 10, 10]]],
    ["INPUT", [[0, -100, 10, 10]]],
  ]);
  assert.deepEqual(maskRects(tab(s), VIEW, IMAGE), [
    { x: 0, y: 0, width: 14, height: 14 },
    { x: 386, y: 286, width: 14, height: 14 },
  ]);
});

test("both snapshots contribute, so a field that moved is painted at both places; equal rectangles count once", () => {
  const before = snapshot([["INPUT", [[10, 10, 10, 10]]]]);
  const after = snapshot([["INPUT", [[10, 60, 10, 10]]]]);
  assert.deepEqual(maskRects(tab(before, after), VIEW, IMAGE), [
    { x: 6, y: 6, width: 18, height: 18 },
    { x: 6, y: 56, width: 18, height: 18 },
  ]);
  assert.equal(maskRects(tab(before, before), VIEW, IMAGE).length, 1);
});

test("fractional bounds round outwards", () => {
  const s = snapshot([["INPUT", [[10.5, 10.5, 10.2, 10.2]]]]);
  assert.deepEqual(maskRects(tab(s), VIEW, IMAGE), [{ x: 6, y: 6, width: 19, height: 19 }]);
});

test("a snapshot of an unexpected shape throws", () => {
  assert.throws(() => maskRects(tab({ documents: [] }), VIEW, IMAGE));
  assert.throws(() => maskRects(tab({ strings: [], documents: "x" }), VIEW, IMAGE));
  assert.throws(() => maskRects([{ layers: [], owners: [], passwords: [] }], VIEW, IMAGE));
});

interface Doc {
  frame: string;
  url?: string;
  scroll?: [number, number] | null;
  nodes: [string, Box, number][];
}

function frames(...docs: Doc[]): unknown {
  const strings: string[] = [];
  const index = (value: string): number => {
    const at = strings.indexOf(value);
    return at === -1 ? strings.push(value) - 1 : at;
  };
  return {
    strings,
    documents: docs.map((doc) => ({
      documentURL: index(doc.url ?? "https://example.com/"),
      frameId: index(doc.frame),
      ...(doc.scroll === null ? {} : { scrollOffsetX: doc.scroll?.[0] ?? 0, scrollOffsetY: doc.scroll?.[1] ?? 0 }),
      nodes: {
        parentIndex: [-1, ...doc.nodes.map(() => 0)],
        nodeType: [9, ...doc.nodes.map(() => 1)],
        nodeName: [index("#document"), ...doc.nodes.map(([name]) => index(name))],
        backendNodeId: [0, ...doc.nodes.map(([, , id]) => id)],
        attributes: [[], ...doc.nodes.map(() => [])],
      },
      layout: { nodeIndex: doc.nodes.map((_, i) => i + 1), bounds: doc.nodes.map(([, box]) => box) },
    })),
  };
}

function quad([x, y, width, height]: Box): number[] {
  return [x, y, x + width, y, x + width, y + height, x, y + height];
}

function box(border: Box, edge = 2, size: [number, number] = [border[2], border[3]]): unknown {
  const [x, y, width, height] = border;
  return {
    model: {
      border: quad(border),
      content: quad([x + edge, y + edge, width - 2 * edge, height - 2 * edge]),
      width: size[0],
      height: size[1],
    },
  };
}

const PAGE = frames({ frame: "MAIN", nodes: [["INPUT", [10, 10, 20, 10], 1], ["IFRAME", [100, 50, 200, 100], 50]] });
const PAGE_INPUT = { x: 6, y: 6, width: 28, height: 18 };
const WHOLE_FRAME = { x: 96, y: 46, width: 208, height: 108 };
const CHILD: Doc = { frame: "F1", url: "https://sheet.example/", scroll: [0, 5], nodes: [["INPUT", [10, 20, 30, 10], 7], ["DIV", [0, 0, 196, 400], 8]] };
const OWNER = { frame: "F1", session: null, node: 50, box: box([100, 50, 200, 100]) };

function withChild(child: unknown, owners: Capture["owners"]): Capture[] {
  return [{ layers: [{ session: null, frame: null, snapshot: PAGE }, { session: "S1", frame: "T-S1", snapshot: child }], owners, passwords: [] }];
}

test("a frame with a known place is not painted, its form fields are, moved by its content box and its scroll", () => {
  assert.deepEqual(maskRects(withChild(frames(CHILD), [OWNER]), VIEW, IMAGE), [PAGE_INPUT, { x: 108, y: 63, width: 38, height: 18 }]);
});

test("a canvas is painted in the main document and in a frame with a known place, while the frame itself stays visible", () => {
  const page = frames({ frame: "MAIN", nodes: [["CANVAS", [10, 200, 50, 40], 2], ["IFRAME", [100, 50, 200, 100], 50]] });
  const child: Doc = { frame: "F1", url: "https://sheet.example/", scroll: [0, 0], nodes: [["CANVAS", [0, 0, 100, 60], 9], ["DIV", [0, 100, 196, 10], 10]] };
  const captures: Capture[] = [{ layers: [{ session: null, frame: null, snapshot: page }, { session: "S1", frame: "T-S1", snapshot: frames(child) }], owners: [OWNER], passwords: [] }];
  assert.deepEqual(maskRects(captures, VIEW, IMAGE), [
    { x: 6, y: 196, width: 58, height: 48 },
    { x: 98, y: 48, width: 108, height: 68 },
  ]);
});

function inDevicePixels(doc: Doc, ratio: number): Doc {
  return {
    ...doc,
    scroll: doc.scroll === null || doc.scroll === undefined ? doc.scroll : [doc.scroll[0] * ratio, doc.scroll[1] * ratio],
    nodes: doc.nodes.map(([name, [x, y, width, height], id]) => [name, [x * ratio, y * ratio, width * ratio, height * ratio], id]),
  };
}

for (const ratio of [1.25, 2, 2.5]) {
  test(`at a device pixel ratio of ${ratio} the snapshot's device pixels land on the same CSS place, in the page and in a placed frame`, () => {
    const view = { ...VIEW, pixelRatio: ratio };
    const page = frames(inDevicePixels({ frame: "MAIN", nodes: [["INPUT", [10, 10, 20, 10], 1], ["IFRAME", [100, 50, 200, 100], 50]] }, ratio));
    const child = frames(inDevicePixels(CHILD, ratio));
    const captures: Capture[] = [{ layers: [{ session: null, frame: null, snapshot: page }, { session: "S1", frame: "T-S1", snapshot: child }], owners: [OWNER], passwords: [] }];
    assert.deepEqual(maskRects(captures, view, IMAGE), [PAGE_INPUT, { x: 108, y: 63, width: 38, height: 18 }]);
    assert.deepEqual(maskRects(captures, view, { width: 400 * ratio, height: 300 * ratio }), [
      { x: Math.floor(6 * ratio), y: Math.floor(6 * ratio), width: Math.ceil(34 * ratio) - Math.floor(6 * ratio), height: Math.ceil(24 * ratio) - Math.floor(6 * ratio) },
      { x: Math.floor(108 * ratio), y: Math.floor(63 * ratio), width: Math.ceil(146 * ratio) - Math.floor(108 * ratio), height: Math.ceil(81 * ratio) - Math.floor(63 * ratio) },
    ]);
  });
}

test("at a device pixel ratio of 2 a password field the page scrolled to is painted where the screenshot shows it", () => {
  const view = { ...VIEW, pageY: 500, layoutY: 500, pixelRatio: 2 };
  const s = snapshot([["INPUT", [[200, 1200, 160, 40]]]]);
  assert.deepEqual(maskRects(tab(s), view, IMAGE), [{ x: 96, y: 96, width: 88, height: 28 }]);
});

test("a frame without an owner, which the read rule did not let through, is painted whole and its fields are not looked at", () => {
  assert.deepEqual(maskRects(withChild(frames(CHILD), []), VIEW, IMAGE), [PAGE_INPUT, WHOLE_FRAME]);
});

test("a nested frame is painted unless it has an owner too; a nested owner sits in its session's viewport", () => {
  const nested: Doc = { frame: "F1", scroll: [0, 5], nodes: [["IFRAME", [0, 0, 50, 40], 60]] };
  const inner: Doc = { frame: "F2", scroll: [0, 0], nodes: [["INPUT", [1, 1, 5, 5], 61]] };
  assert.deepEqual(maskRects(withChild(frames(nested, inner), [OWNER]), VIEW, IMAGE), [PAGE_INPUT, { x: 98, y: 43, width: 58, height: 48 }]);
  const innerOwner = { frame: "F2", session: "S1", node: 60, box: box([0, -5, 50, 40]) };
  assert.deepEqual(maskRects(withChild(frames(nested, inner), [OWNER, innerOwner]), VIEW, IMAGE), [PAGE_INPUT, { x: 101, y: 46, width: 13, height: 13 }]);
  assert.deepEqual(maskRects(withChild(frames(nested, inner), [innerOwner]), VIEW, IMAGE), [PAGE_INPUT, WHOLE_FRAME]);
});

test("a nested frame of another origin than its parent frame stays painted whole even with an owner", () => {
  const nested: Doc = { frame: "F1", url: "https://sheet.example/", scroll: [0, 5], nodes: [["IFRAME", [0, 0, 50, 40], 60]] };
  const inner: Doc = { frame: "F2", url: "https://example.com/", scroll: [0, 0], nodes: [["INPUT", [1, 1, 5, 5], 61]] };
  const innerOwner = { frame: "F2", session: "S1", node: 60, box: box([0, -5, 50, 40]) };
  assert.deepEqual(maskRects(withChild(frames(nested, inner), [OWNER, innerOwner]), VIEW, IMAGE), [PAGE_INPUT, { x: 98, y: 43, width: 58, height: 48 }]);
});

test("a same-process frame of the tab's snapshot opens through its owner like a frame session", () => {
  const page = frames({ frame: "MAIN", nodes: [["IFRAME", [100, 50, 200, 100], 50]] }, { ...CHILD, frame: "F1" });
  assert.deepEqual(maskRects([{ layers: [{ session: null, frame: null, snapshot: page }], owners: [OWNER], passwords: [] }], VIEW, IMAGE), [{ x: 108, y: 63, width: 38, height: 18 }]);
});

test("the owner's place comes from the layout viewport and the image from the visual one", () => {
  const page = frames({ frame: "MAIN", nodes: [["IFRAME", [100, 550, 200, 100], 50]] });
  const owner = { ...OWNER, box: box([100, 50, 200, 100]) };
  const view = { ...VIEW, pageY: 520, layoutY: 500 };
  const layers = [{ session: null, frame: null, snapshot: page }, { session: "S1", frame: "T-S1", snapshot: frames({ ...CHILD, scroll: [0, 0] }) }];
  assert.deepEqual(maskRects([{ layers, owners: [owner], passwords: [] }], view, IMAGE), [{ x: 108, y: 48, width: 38, height: 18 }]);
});

test("a frame whose place or fields cannot be established is painted whole", () => {
  const cases: [string, unknown, Capture["owners"]][] = [
    ["rotated", frames(CHILD), [{ ...OWNER, box: { model: { ...(box([100, 50, 200, 100]) as { model: object }).model, border: [100, 50, 300, 60, 290, 160, 90, 150] } } }]],
    ["scaled", frames(CHILD), [{ ...OWNER, box: box([100, 50, 200, 100], 2, [100, 50]) }]],
    ["moved since the snapshot", frames(CHILD), [{ ...OWNER, box: box([100, 90, 200, 100]) }]],
    ["no box", frames(CHILD), [{ ...OWNER, box: null }]],
    ["a short quad", frames(CHILD), [{ ...OWNER, box: { model: { border: [1, 2, 3], content: [1, 2, 3], width: 200, height: 100 } } }]],
    ["not a frame element", frames(CHILD), [{ ...OWNER, node: 1 }]],
    ["an owner node the snapshot lacks", frames(CHILD), [{ ...OWNER, node: 99 }]],
    ["no scroll offset", frames({ ...CHILD, scroll: null }), [OWNER]],
    ["field bounds of an unexpected shape", frames({ ...CHILD, nodes: [["INPUT", [10, 20] as unknown as Box, 7]] }), [OWNER]],
    ["a snapshot of an unexpected shape", { documents: "x" }, [OWNER]],
  ];
  for (const [name, child, owners] of cases) {
    assert.deepEqual(maskRects(withChild(child, owners), VIEW, IMAGE), [PAGE_INPUT, WHOLE_FRAME], name);
  }
});

const SHEET = new Set(["https://sheet.example"]);

function withCanvases(owners: Capture["owners"]): Capture[] {
  const page = frames({ frame: "MAIN", nodes: [["CANVAS", [10, 200, 50, 40], 2], ["IFRAME", [100, 50, 200, 100], 50]] });
  const child: Doc = {
    frame: "F1",
    url: "https://sheet.example/",
    scroll: [0, 0],
    nodes: [
      ["CANVAS", [0, 0, 100, 60], 9],
      ["INPUT", [0, 70, 20, 10], 10],
      ["OBJECT", [30, 70, 20, 10], 11],
      ["EMBED", [60, 70, 20, 10], 12],
    ],
  };
  return [{ layers: [{ session: null, frame: null, snapshot: page }, { session: "S1", frame: "T-S1", snapshot: frames(child) }], owners, passwords: [] }];
}

const PAGE_CANVAS = { x: 6, y: 196, width: 58, height: 48 };
const FRAME_FIELDS = [
  { x: 98, y: 118, width: 28, height: 18 },
  { x: 128, y: 118, width: 28, height: 18 },
  { x: 158, y: 118, width: 28, height: 18 },
];

test("a canvas and a plain field are left unpainted only in a document whose origin works from screenshots; objects and embeds stay painted", () => {
  assert.deepEqual(maskRects(withCanvases([OWNER]), VIEW, IMAGE, SHEET), [PAGE_CANVAS, ...FRAME_FIELDS.slice(1)]);
  assert.deepEqual(maskRects(withCanvases([OWNER]), VIEW, IMAGE, new Set(["https://example.com"])), [
    { x: 98, y: 48, width: 108, height: 68 },
    ...FRAME_FIELDS,
  ]);
});

test("without a site that works from screenshots every canvas is painted as before", () => {
  assert.deepEqual(maskRects(withCanvases([OWNER]), VIEW, IMAGE), [PAGE_CANVAS, { x: 98, y: 48, width: 108, height: 68 }, ...FRAME_FIELDS]);
});

test("a frame of a site that works from screenshots stays painted whole when the read rule did not let it through", () => {
  assert.deepEqual(maskRects(withCanvases([]), VIEW, IMAGE, SHEET), [PAGE_CANVAS, WHOLE_FRAME]);
});

function fieldPage(url: string, body: DomNode[], passwords: string[] = []): Capture[] {
  return [{ layers: [{ session: null, frame: null, snapshot: domSnapshot({ url, body }) }], owners: [], passwords }];
}

const SETTINGS: DomNode[] = [
  ["INPUT", { type: "text", "aria-label": "Merge request title template", $id: 31, $box: "10,10,100,10", $value: "Draft: %{title}" }],
  ["INPUT", { type: "checkbox", "aria-label": "Delete source branch", $id: 32, $box: "10,30,10,10", $checked: true }],
  ["SELECT", { "aria-label": "Merge method", $id: 33, $box: "10,50,100,10" }, ["OPTION", { $selected: true }, "Merge commit"]],
  ["TEXTAREA", { "aria-label": "Description template", $id: 34, $box: "10,70,100,20", $value: "Closes #1" }],
  ["INPUT", { type: "email", autocomplete: "email", "aria-label": "Notification email", $id: 35, $box: "10,100,100,10", $value: "anna@example.com" }],
  ["INPUT", { type: "password", "aria-label": "Webhook secret", $id: 41, $box: "200,10,100,10" }],
  ["INPUT", { type: "text", autocomplete: "current-password", $id: 42, $box: "200,30,100,10" }],
  ["INPUT", { type: "text", autocomplete: "one-time-code", $id: 43, $box: "200,50,100,10" }],
  ["INPUT", { type: "text", autocomplete: "billing cc-number", $id: 44, $box: "200,70,100,10" }],
  ["INPUT", { type: "text", autocomplete: "shipping postal-code", $id: 45, $box: "200,90,100,10" }],
  ["TEXTAREA", { "aria-label": "Address", autocomplete: "street-address", $id: 46, $box: "200,110,100,20" }],
  ["SELECT", { "aria-label": "Country", autocomplete: "country", $id: 47, $box: "200,140,100,10" }, ["OPTION", {}, "Poland"]],
  ["INPUT", { type: "text", "aria-label": "Deploy token", $id: 48, $box: "200,160,100,10", $value: "glpat-" + "abcdefghijklmnopqrstuvwxyz" }],
  ["TEXTAREA", { "aria-label": "Notes", $id: 49, $box: "200,180,100,20", $value: "key eyJ" + "hbGciOiJIUzI1.eyJ" + "zdWIiOiIxMjM0.SflKxwRJSMeKKF2QT4fwpM" }],
  ["INPUT", { type: "text", "aria-label": "PIN", $id: 50, $box: "200,210,100,10" }],
  ["INPUT", { type: "text", "aria-label": "Shown password", $id: 51, $box: "200,230,100,10" }],
];
const KEPT_PAINTED = [10, 30, 50, 70, 90, 110, 140, 160, 180, 210, 230].map((top) => ({ x: 196, y: top - 4, height: [110, 180].includes(top) ? 28 : 18 }));

test("on a site that works from screenshots a settings form shows its text fields, checkbox and select, and keeps password, code, address, card and secret-shaped fields painted", () => {
  const rects = maskRects(fieldPage("https://gitlab.example.com/settings", SETTINGS, [":51"]), VIEW, IMAGE, new Set(["https://gitlab.example.com"]));
  assert.deepEqual(
    rects.map(({ x, y, height }) => ({ x, y, height })),
    KEPT_PAINTED,
  );
  const unflagged = maskRects(fieldPage("https://gitlab.example.com/settings", SETTINGS, [":51"]), VIEW, IMAGE, new Set(["https://other.example"]));
  assert.equal(unflagged.length, SETTINGS.length);
});

test("a field that was a password before show password stays painted only by its own frame's key", () => {
  const shown: DomNode[] = [["INPUT", { type: "text", "aria-label": "Secret", $id: 7, $box: "10,10,20,10" }]];
  const flagged = new Set(["https://sheet.example"]);
  assert.deepEqual(maskRects(fieldPage("https://sheet.example/", shown, [":7"]), VIEW, IMAGE, flagged), [PAGE_INPUT]);
  assert.deepEqual(maskRects(fieldPage("https://sheet.example/", shown, ["T-S1:7"]), VIEW, IMAGE, flagged), []);
});

test("a field named by its label element is judged by that label, as the classifier sees it", () => {
  const labelled: DomNode[] = [["LABEL", {}, "PIN code ", ["INPUT", { type: "text", $id: 7, $box: "10,10,20,10" }]]];
  assert.deepEqual(maskRects(fieldPage("https://sheet.example/", labelled), VIEW, IMAGE, new Set(["https://sheet.example"])), [PAGE_INPUT]);
});

test("a snapshot whose node arrays do not line up keeps every field of a flagged document painted", () => {
  const shown: DomNode[] = [["INPUT", { type: "text", "aria-label": "Name", $id: 7, $box: "10,10,20,10" }]];
  const flagged = new Set(["https://sheet.example"]);
  const broken = (change: (nodes: Record<string, unknown>) => void): Capture[] => {
    const snapshot = domSnapshot({ url: "https://sheet.example/", body: shown }) as { documents: { nodes: Record<string, unknown> }[] };
    const nodes = snapshot.documents[0]?.nodes;
    assert.ok(nodes !== undefined);
    change(nodes);
    return [{ layers: [{ session: null, frame: null, snapshot }], owners: [], passwords: [] }];
  };
  for (const [name, change] of [
    ["no attributes", (nodes: Record<string, unknown>) => delete nodes["attributes"]],
    ["attributes of another length", (nodes: Record<string, unknown>) => (nodes["attributes"] = [[]])],
    ["backend ids of another length", (nodes: Record<string, unknown>) => (nodes["backendNodeId"] = [1])],
    ["values without their indexes", (nodes: Record<string, unknown>) => (nodes["inputValue"] = { index: [], value: [0] })],
    ["a value outside the strings", (nodes: Record<string, unknown>) => (nodes["textValue"] = { index: [3], value: [9999] })],
  ] as const) {
    assert.deepEqual(maskRects(broken(change), VIEW, IMAGE, flagged), [PAGE_INPUT], name);
  }
});

test("a field whose facts cannot be read stays painted on a site that works from screenshots", () => {
  const shown: DomNode[] = [["INPUT", { type: "text", "aria-label": "Name", $id: 7, $box: "10,10,20,10" }]];
  const broken = fieldPage("https://sheet.example/", shown).map((capture) => ({ ...capture, passwords: null as unknown as string[] }));
  assert.deepEqual(maskRects(broken, VIEW, IMAGE, new Set(["https://sheet.example"])), [PAGE_INPUT]);
});

test("a canvas in an about:blank or about:srcdoc frame of a page that works from screenshots stays painted", () => {
  for (const url of ["about:blank", "about:srcdoc"]) {
    const page = frames(
      { url: "https://sheet.example/", frame: "MAIN", nodes: [["CANVAS", [10, 200, 50, 40], 2], ["IFRAME", [100, 50, 200, 100], 50]] },
      { frame: "F1", url, scroll: [0, 0], nodes: [["CANVAS", [0, 0, 100, 60], 9]] },
    ) as { documents: { nodes: Record<string, unknown> }[] };
    const main = page.documents[0];
    assert.ok(main !== undefined);
    main.nodes["contentDocumentIndex"] = { index: [2], value: [1] };
    assert.deepEqual(maskRects([{ layers: [{ session: null, frame: null, snapshot: page }], owners: [OWNER], passwords: [] }], VIEW, IMAGE, SHEET), [{ x: 98, y: 48, width: 108, height: 68 }], url);
  }
});

const ANY_SITE = (): boolean => true;

function page(...nodes: [string, Box, number][]): Capture {
  return { layers: [{ session: null, frame: null, snapshot: frames({ frame: "MAIN", nodes }) }], owners: [], passwords: [] };
}

test("a document whose painted canvases cover a quarter of the view or more is a site to offer working from screenshots", () => {
  assert.deepEqual(canvasSites(page(["CANVAS", [0, 0, 400, 75], 1]), VIEW, new Set(), ANY_SITE), ["https://example.com"]);
  assert.deepEqual(canvasSites(page(["CANVAS", [0, 0, 400, 74], 1]), VIEW, new Set(), ANY_SITE), []);
  assert.deepEqual(canvasSites(page(["CANVAS", [0, 0, 400, 40], 1], ["CANVAS", [0, 50, 400, 40], 2]), VIEW, new Set(), ANY_SITE), ["https://example.com"]);
  assert.deepEqual(canvasSites(page(["INPUT", [0, 0, 400, 300], 1]), VIEW, new Set(), ANY_SITE), []);
});

test("only the part of a canvas inside the view counts", () => {
  assert.deepEqual(canvasSites(page(["CANVAS", [0, 250, 400, 200], 1]), VIEW, new Set(), ANY_SITE), []);
  assert.deepEqual(canvasSites(page(["CANVAS", [0, 500, 400, 200], 1]), { ...VIEW, pageY: 400 }, new Set(), ANY_SITE), ["https://example.com"]);
});

test("a document that already works from screenshots or a frame painted whole is no site to offer", () => {
  assert.deepEqual(canvasSites(page(["CANVAS", [0, 0, 400, 300], 1]), VIEW, new Set(["https://example.com"]), ANY_SITE), []);
  const child = frames({ frame: "F1", url: "https://sheet.example/", scroll: [0, 0], nodes: [["CANVAS", [0, 0, 196, 96], 9]] });
  const big = { ...VIEW, clientWidth: 200, clientHeight: 150 };
  const capture = (owners: Capture["owners"]): Capture => ({ layers: [{ session: null, frame: null, snapshot: PAGE }, { session: "S1", frame: "T-S1", snapshot: child }], owners });
  assert.deepEqual(canvasSites(capture([OWNER]), big, new Set(), ANY_SITE), ["https://sheet.example"]);
  assert.deepEqual(canvasSites(capture([]), big, new Set(), ANY_SITE), []);
});

test("a document on a site the session may not work on is no site to offer", () => {
  const child = frames({ frame: "F1", url: "https://sheet.example/", scroll: [0, 0], nodes: [["CANVAS", [0, 0, 196, 96], 9]] });
  const big = { ...VIEW, clientWidth: 200, clientHeight: 150 };
  const capture: Capture = { layers: [{ session: null, frame: null, snapshot: PAGE }, { session: "S1", frame: "T-S1", snapshot: child }], owners: [OWNER] };
  assert.deepEqual(canvasSites(capture, big, new Set(), (origin) => origin !== "https://sheet.example"), []);
  assert.deepEqual(canvasSites(page(["CANVAS", [0, 0, 400, 300], 1]), VIEW, new Set(), (origin) => origin !== "https://example.com"), []);
});

test("a frame owner is in place only when Chrome gives the same eight-number content quad", () => {
  const quad = [40, 10, 90, 10, 90, 40, 40, 40];
  const box = (ownerQuad: number[]): FrameBox => ({
    frame: "F1",
    session: "S1",
    owner: { session: null, node: 50 },
    ownerQuad,
    origin: "https://docs.example.org",
    urlOrigin: "https://docs.example.org",
    content: { x: 40, y: 10, width: 50, height: 30 },
  });
  const model = (content: unknown): unknown => ({ model: { content } });
  assert.equal(ownerInPlace(box(quad), model(quad)), true);
  assert.equal(ownerInPlace(box(quad), model([41, 10, 90, 10, 90, 40, 40, 40])), false);
  assert.equal(ownerInPlace(box(quad), null), false);
  assert.equal(ownerInPlace(box([]), null), false);
  assert.equal(ownerInPlace(box([]), model([])), false);
  assert.equal(ownerInPlace(box([1, 2, 3, 4]), model([1, 2, 3, 4])), false);
});

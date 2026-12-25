import assert from "node:assert/strict";
import { test } from "node:test";
import { basisDigest } from "../src/sw/basis.ts";
import { bytesToHex } from "../src/sw/bytes.ts";
import type { FormField } from "../src/sw/classify.ts";

type BasisInput = Parameters<typeof basisDigest>[0];

function field(id: number, value: string, extra: Partial<FormField> = {}): FormField {
  return {
    backendNodeId: id,
    name: `Field ${id}`,
    inputType: "text",
    autocomplete: null,
    attributes: "",
    wasPassword: false,
    value,
    checked: null,
    visible: true,
    textEntry: true,
    ...extra,
  };
}

function basis(extra: Partial<BasisInput> = {}): BasisInput {
  return {
    classification: { kind: "submit", userStep: null },
    topOrigin: "https://jira.example.com",
    frameOrigin: "https://jira.example.com",
    destinationOrigin: "https://jira.example.com",
    target: {
      backendNodeId: 31,
      role: "button",
      name: "Zapisz zmiany",
      description: "",
      tag: "button",
      inputType: null,
      autocomplete: null,
      attributes: "",
      wasPassword: false,
      submitsForm: true,
      text: "Zapisz",
    },
    form: { method: "post", actionUrl: "https://jira.example.com/secure/Save.jspa?x=1", search: false, defaultButtonName: null, fields: [field(40, "Gotowe")] },
    point: null,
    ...extra,
  };
}

async function hex(input: BasisInput): Promise<string> {
  return bytesToHex(await basisDigest(input));
}

test("the basis digest is SHA-256 of the labelled, length-prefixed encoding", async () => {
  assert.equal(await hex(basis()), "16e5764f05a58b7244e9867e7c99faadb0447890b2114fb42ea948570629e476");
  assert.equal(
    await hex(basis({ target: null, form: null, destinationOrigin: null, classification: { kind: "read", userStep: null } })),
    "3862c361c1230ce587581a5d6432125bb24e0f77c6a6c077d44540a2976e362d",
  );
});

test("a changed form field gives a different basis", async () => {
  const base = await hex(basis());
  const changed = basis();
  changed.form = { ...changed.form!, fields: [field(40, "Gotowe!")] };
  assert.notEqual(await hex(changed), base);
  const ticked = basis();
  ticked.form = { ...ticked.form!, fields: [field(40, "Gotowe", { checked: true })] };
  assert.notEqual(await hex(ticked), base);
  const added = basis();
  added.form = { ...added.form!, fields: [field(40, "Gotowe"), field(41, "")] };
  assert.notEqual(await hex(added), base);
});

test("the target node, its role and name, the kind, the step and every origin each change the basis", async () => {
  const base = basis();
  const variants: BasisInput[] = [
    basis({ target: { ...base.target!, backendNodeId: 32 } }),
    basis({ target: { ...base.target!, role: "link" } }),
    basis({ target: { ...base.target!, name: "Usuń" } }),
    basis({ target: { ...base.target!, text: "Usuń" } }),
    basis({ classification: { kind: "delete", userStep: null } }),
    basis({ classification: { kind: "submit", userStep: "grant" } }),
    basis({ topOrigin: "https://other.example.com" }),
    basis({ frameOrigin: "https://frame.example.com" }),
    basis({ destinationOrigin: null }),
    basis({ form: { ...base.form!, method: "get" } }),
    basis({ form: { ...base.form!, actionUrl: "https://jira.example.com/secure/Delete.jspa" } }),
    basis({ form: null }),
    basis({ target: null }),
  ];
  const all = new Set([await hex(base), ...(await Promise.all(variants.map(hex)))]);
  assert.equal(all.size, variants.length + 1);
});

test("the query of the form action does not change the basis", async () => {
  const base = basis();
  assert.equal(await hex(basis({ form: { ...base.form!, actionUrl: "https://jira.example.com/secure/Save.jspa?x=2" } })), await hex(base));
});

test("a password, code or card field enters the basis by its length only", async () => {
  const secret = (value: string, extra: Partial<FormField>) => {
    const input = basis();
    input.form = { ...input.form!, fields: [field(40, value, extra)] };
    return hex(input);
  };
  for (const extra of [
    { inputType: "password" },
    { wasPassword: true, inputType: "text" },
    { autocomplete: "one-time-code" },
    { autocomplete: "cc-number" },
  ]) {
    assert.equal(await secret("hunter22", extra), await secret("xxxxxxxx", extra), JSON.stringify(extra));
    assert.notEqual(await secret("hunter22", extra), await secret("hunter2", extra), JSON.stringify(extra));
  }
  assert.notEqual(await secret("hunter22", {}), await secret("xxxxxxxx", {}));
  assert.equal(await secret("4111 1111 1111 1111", {}), await secret("5500 0000 0000 0004", {}));
  assert.notEqual(await secret("4111 1111 1111 1112", {}), await secret("5500 0000 0000 0005", {}));
});

test("the point and the view metrics of a point action enter the basis", async () => {
  const metrics = { pageX: 0, pageY: 0, layoutX: 0, layoutY: 0, clientWidth: 100, clientHeight: 50, zoom: 1, scale: 1, pixelRatio: 1 };
  const at = await hex(basis({ point: { x: 60, y: 20, metrics } }));
  assert.notEqual(at, await hex(basis()));
  for (const point of [
    { x: 61, y: 20, metrics },
    { x: 60, y: 20, metrics: { ...metrics, pageY: 30 } },
    { x: 60, y: 20, metrics: { ...metrics, zoom: 1.25 } },
    { x: 60, y: 20, metrics: { ...metrics, zoom: null } },
    { x: 60, y: 20, metrics: { ...metrics, scale: 1.5 } },
  ]) {
    assert.notEqual(await hex(basis({ point })), at, JSON.stringify(point));
  }
  assert.equal(await hex(basis({ point: { x: 60, y: 20, metrics: { ...metrics } } })), at);
});

import assert from "node:assert/strict";
import { test } from "node:test";
import { asSnapshot, attributeValue, numbers, stringAt } from "../src/sw/snapshot.ts";

test("a DOMSnapshot result decodes to its strings and documents; another shape throws", () => {
  assert.deepEqual(asSnapshot({ strings: ["a", "b"], documents: [{}], extra: 1 }), { strings: ["a", "b"], documents: [{}] });
  for (const value of [null, { strings: [1], documents: [] }, { strings: [] }, { strings: [], documents: {} }]) {
    assert.throws(() => asSnapshot(value), /unexpected DOMSnapshot shape/);
  }
});

test("numbers keeps only an all-number array and stringAt reads a string index, empty otherwise", () => {
  assert.deepEqual(numbers([1, 2]), [1, 2]);
  assert.deepEqual(numbers([1, "2"]), []);
  assert.deepEqual(numbers(undefined), []);
  assert.equal(stringAt(["a", "b"], 1), "b");
  assert.equal(stringAt(["a"], 5), "");
  assert.equal(stringAt(["a"], "0"), "");
});

test("attributeValue finds an attribute by its lower-case name in the name and value index pairs", () => {
  const strings = ["HREF", "/next", "class", "x", ""];
  assert.equal(attributeValue([2, 3, 0, 1], strings, "href"), "/next");
  assert.equal(attributeValue([0, 4], strings, "href"), "");
  assert.equal(attributeValue([2, 3], strings, "href"), null);
  assert.equal(attributeValue("x", strings, "href"), null);
});

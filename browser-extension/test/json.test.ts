import assert from "node:assert/strict";
import { test } from "node:test";
import { JsonError, parseStrictJson } from "../src/sw/json.ts";

test("parses the JSON grammar like JSON.parse", () => {
  const samples = [
    '{"a":1,"b":[true,false,null],"c":"x\\u00e9\\n","d":{"e":-1.5e3}}',
    "[]",
    '""',
    "0",
    ' { "k" : [ 1 , 2 ] } ',
    '"\\ud83d\\ude00"',
  ];
  for (const sample of samples) {
    assert.deepEqual(JSON.parse(JSON.stringify(parseStrictJson(sample))), JSON.parse(sample));
  }
});

test("rejects duplicate keys at any depth", () => {
  assert.throws(() => parseStrictJson('{"a":1,"a":2}'), JsonError);
  assert.throws(() => parseStrictJson('{"o":{"x":1,"x":1}}'), JsonError);
  assert.throws(() => parseStrictJson('[{"k":1,"k":2}]'), JsonError);
});

test("rejects malformed input that JSON.parse would also reject", () => {
  for (const bad of ["{", '{"a":1,}', "[1,]", "01", "'x'", '{"a" 1}', "tru", '"\u0001"', '"\\x"', "1 2", "NaN", "1e999"]) {
    assert.throws(() => parseStrictJson(bad), JsonError, bad);
  }
});

test("keeps __proto__ as a plain key without touching the prototype", () => {
  const value = parseStrictJson('{"__proto__":{"polluted":true}}') as Record<string, unknown>;
  assert.deepEqual(Object.keys(value), ["__proto__"]);
  assert.equal(({} as Record<string, unknown>)["polluted"], undefined);
});

test("limits nesting depth", () => {
  assert.throws(() => parseStrictJson("[".repeat(100) + "]".repeat(100)), JsonError);
});

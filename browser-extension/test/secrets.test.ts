import assert from "node:assert/strict";
import { test } from "node:test";
import { ELEMENT_BOUNDARY, redactSecrets, SECRET_MARKER } from "../src/sw/secrets.ts";
import { ADVERSARIAL_BUDGET_MS, ADVERSARIAL_TEXTS, elapsedMs } from "./support/adversarial.ts";

const M = SECRET_MARKER;

test("the marker is the Polish text the tool description names", () => {
  assert.equal(M, "[ukryto sekret]");
});

const CASES: [string, string, string][] = [
  ["GitHub token", "ghp_" + "A1b2C3d4E5f6G7h8I9j0", "ghp_" + "A1b2C3d4E5f6G7h8I9j"],
  ["GitLab token", "glpat-" + "abc_DEF-123_ghi-456jk", "glpat-" + "abc_DEF-123_ghi-456"],
  ["Slack token", "xoxb-" + "1234567890-abc", "xoxb-" + "123456789"],
  ["AWS key id", "AKIA" + "ABCDEFGHIJ012345", "AKIA" + "ABCDEFGHIJ01234"],
  ["OpenAI style key", "sk-" + "proj_ABCDEFGHIJ-1234567", "sk-" + "proj_ABCDEFGHIJ-123"],
  [
    "JWT",
    "eyJhbGciOiJIUzI1NiJ9" + "." + "eyJzdWIiOiIxMjM0In0" + "." + "dBjftJeZ4CVPmB92K27uhbUJU1p1r",
    "eyJhbGciOiJIUzI1NiJ9" + "." + "eyJzdWIi" + "." + "short",
  ],
];

for (const [name, positive, nearMiss] of CASES) {
  test(`${name}: a match is replaced, a near miss stays`, () => {
    assert.equal(redactSecrets(`token ${positive} end`), `token ${M} end`);
    assert.equal(redactSecrets(positive), M);
    assert.equal(redactSecrets(`token ${nearMiss} end`), `token ${nearMiss} end`);
  });
}

test("a prefix inside a longer word is not a match", () => {
  for (const word of ["task-" + "abcdefghijklmnopqrstuvwxyz", "desk-" + "A".repeat(24), "risk-" + "a1".repeat(12)]) {
    assert.equal(redactSecrets(word), word);
  }
  for (const glued of ["xghp_" + "A1b2C3d4E5f6G7h8I9j0", "_AKIA" + "ABCDEFGHIJ012345", "9sk-" + "A".repeat(24)]) {
    assert.equal(redactSecrets(glued), glued);
  }
  assert.equal(redactSecrets("(sk-" + "A".repeat(24) + ")"), `(${M})`);
});

test("a hyphen before a prefix is a boundary", () => {
  assert.equal(redactSecrets("x-sk-" + "A".repeat(24)), `x-${M}`);
  assert.equal(redactSecrets("key-ghp_" + "A1b2C3d4E5f6G7h8I9j0"), `key-${M}`);
  assert.equal(redactSecrets("id-AKIA" + "ABCDEFGHIJ012345"), `id-${M}`);
});

test("a PEM private key is replaced up to its end marker, or to the end of the text without one", () => {
  const key = "-----BEGIN RSA PRIVATE KEY-----\nMIIEow\nIBAAK\n-----END RSA PRIVATE KEY-----";
  assert.equal(redactSecrets(`before\n${key}\nafter`), `before\n${M}\nafter`);
  assert.equal(redactSecrets("x -----BEGIN PRIVATE KEY-----\nMIIE rest of the page"), `x ${M}`);
  const pub = "-----BEGIN PUBLIC KEY-----\nMIIB\n-----END PUBLIC KEY-----";
  assert.equal(redactSecrets(pub), pub);
});

test("several secrets in one text are each replaced", () => {
  const text = `a ${"ghp_" + "x".repeat(30)} b ${"AKIA" + "Z".repeat(16)} c`;
  assert.equal(redactSecrets(text), `a ${M} b ${M} c`);
});

test("an element boundary satisfies the left boundary of a prefix and is removed from the result", () => {
  const B = ELEMENT_BOUNDARY;
  assert.equal(redactSecrets(`API key${B}sk-${"A".repeat(24)}`), `API key${M}`);
  assert.equal(redactSecrets(`ghp_${B}A1b2C3d4E5${B}f6G7h8I9j0`), M);
  assert.equal(redactSecrets(`foo${B}bar${B}`), "foobar");
  assert.equal(redactSecrets(`a${B}bghp_${"A".repeat(24)}`), `abghp_${"A".repeat(24)}`);
});

test("a rejected candidate does not hide a match that starts inside it", () => {
  assert.equal(redactSecrets("xsk-sk-" + "A".repeat(24)), `xsk-${M}`);
  assert.equal(redactSecrets("xghp_" + "A".repeat(24) + " ghp_" + "B".repeat(24)), `xghp_${"A".repeat(24)} ${M}`);
});

for (const [name, text] of ADVERSARIAL_TEXTS) {
  test(`512 KB of crafted "${name}" text is scanned within the time budget`, () => {
    let result = "";
    const ms = elapsedMs(() => {
      result = redactSecrets(text);
    });
    assert.equal(result, text);
    assert.ok(ms < ADVERSARIAL_BUDGET_MS, `${ms.toFixed(0)} ms`);
  });
}

test("a long token run with a failed JWT candidate still redacts a later secret in the same run", () => {
  assert.equal(redactSecrets("-eyJabc-sk-" + "A".repeat(24)), `-eyJabc-${M}`);
  assert.equal(redactSecrets("-eyJabcdefghij-eyJ" + "a".repeat(8) + ".eyJ" + "b".repeat(8) + "." + "c".repeat(8)), `-${M}`);
});

test("a PEM start overlapping the end of a failed candidate is still found", () => {
  assert.equal(redactSecrets("sk-----BEGIN RSA PRIVATE KEY-----\nMIIE"), `sk${M}`);
});

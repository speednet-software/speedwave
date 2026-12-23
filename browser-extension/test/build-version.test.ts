import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { after, before, test } from "node:test";
import { buildAll } from "../build.mjs";
import { ROOT } from "./support/source.ts";

let out = "";

before(() => {
  out = mkdtempSync(join(tmpdir(), "speedwave-ext-version-"));
});

after(() => {
  rmSync(out, { recursive: true, force: true });
});

function manifest(root: string, variant: string): Record<string, unknown> {
  return JSON.parse(readFileSync(join(root, variant, "manifest.json"), "utf8")) as Record<string, unknown>;
}

function source(): Record<string, unknown> {
  return JSON.parse(readFileSync(join(ROOT, "public", "manifest.json"), "utf8")) as Record<string, unknown>;
}

test("a release version is written into the manifest of every variant", async () => {
  const root = join(out, "plain");
  await buildAll(root, "1.2.3");
  for (const variant of ["store", "dev"]) {
    assert.equal(manifest(root, variant)["version"], "1.2.3", variant);
  }
});

test("a build number is joined with a dot", async () => {
  const root = join(out, "beta");
  await buildAll(root, "1.2.3+4");
  for (const variant of ["store", "dev"]) {
    assert.equal(manifest(root, variant)["version"], "1.2.3.4", variant);
  }
});

test("stamping the version changes nothing else in the manifest", async () => {
  const root = join(out, "rest");
  await buildAll(root, "1.2.3");
  const { version: storeVersion, ...store } = manifest(root, "store");
  const { version: devVersion, key, ...dev } = manifest(root, "dev");
  const { version: _version, ...rest } = source();
  assert.deepEqual(store, rest);
  assert.deepEqual(dev, rest);
  assert.equal(storeVersion, devVersion);
  assert.equal(key, readFileSync(join(ROOT, "keys", "dev-key.pub.b64"), "utf8").trim());
});

test("the command line takes --version", () => {
  const root = join(out, "cli");
  execFileSync("node", ["build.mjs", "--out", root, "--version", "2.0.0+9"], { cwd: ROOT });
  assert.equal(manifest(root, "dev")["version"], "2.0.0.9");
});

test("the command line fails on a bad version and builds nothing", () => {
  const root = join(out, "bad");
  const run = spawnSync("node", ["build.mjs", "--out", root, "--version", "v2.0"], { cwd: ROOT, encoding: "utf8" });
  assert.notEqual(run.status, 0);
  assert.match(run.stderr, /invalid extension version/);
  assert.throws(() => readFileSync(join(root, "dev", "manifest.json")));
});

test("without a version the manifest stays as in public/manifest.json", async () => {
  const root = join(out, "none");
  await buildAll(root);
  assert.equal(manifest(root, "store")["version"], source()["version"]);
  assert.equal(manifest(root, "dev")["version"], source()["version"]);
});

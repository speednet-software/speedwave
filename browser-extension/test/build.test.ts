import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, relative } from "node:path";
import { after, before, test } from "node:test";
import { buildAll } from "../build.mjs";
import { FORBIDDEN, filesUnder, ROOT } from "./support/source.ts";

const DEV_EXTENSION_ID = "idfhaokoogcmdgjaippibfcflfaoafda";
let out = "";

before(async () => {
  out = mkdtempSync(join(tmpdir(), "speedwave-ext-build-"));
  await buildAll(out);
});

after(() => {
  rmSync(out, { recursive: true, force: true });
});

function read(variant: string, file: string): string {
  return readFileSync(join(out, variant, file), "utf8");
}

export function extensionIdFromKey(base64Der: string): string {
  const hex = createHash("sha256").update(Buffer.from(base64Der, "base64")).digest("hex").slice(0, 32);
  return [...hex].map((ch) => String.fromCharCode(97 + parseInt(ch, 16))).join("");
}

test("both variants contain the same file set and no source maps", () => {
  const expected = [
    "_locales/en/messages.json",
    "_locales/pl/messages.json",
    "fonts/inter-400.woff2",
    "fonts/inter-500.woff2",
    "fonts/inter-600.woff2",
    "fonts/inter-OFL.txt",
    "fonts/jetbrains-mono-400.woff2",
    "fonts/jetbrains-mono-500.woff2",
    "fonts/jetbrains-mono-OFL.txt",
    "manifest.json",
    "panel.css",
    "panel.html",
    "panel.js",
    "sw.js",
  ];
  for (const variant of ["store", "dev"]) {
    const files = filesUnder(join(out, variant), [""]).map((p) => relative(join(out, variant), p).split("\\").join("/"));
    assert.deepEqual(files, expected, variant);
    assert.doesNotMatch(read(variant, "sw.js") + read(variant, "panel.js"), /sourceMappingURL/);
  }
});

test("the panel loads its fonts from the extension package, never from the network", () => {
  for (const variant of ["store", "dev"]) {
    const css = read(variant, "panel.css");
    const faces = [...css.matchAll(/@font-face \{([^}]*)\}/g)].map((m) => m[1] ?? "");
    assert.equal(faces.length, 5, variant);
    for (const face of faces) {
      assert.match(face, /font-display: swap;/);
      const url = /src: url\("([^"]+)"\) format\("woff2"\);/.exec(face)?.[1];
      assert.match(url ?? "", /^fonts\/[a-z0-9-]+\.woff2$/);
      assert.ok(readFileSync(join(out, variant, url ?? "")).length > 1000, url);
    }
    assert.equal([...css.matchAll(/url\(/g)].length, faces.length, "no url() outside the font faces");
    assert.doesNotMatch(css, /https?:|\/\/|@import/);
  }
});

test("the store manifest is a verbatim copy and the dev manifest only adds the key", () => {
  const source = readFileSync(join(ROOT, "public", "manifest.json"), "utf8");
  assert.equal(read("store", "manifest.json"), source);
  const dev = JSON.parse(read("dev", "manifest.json")) as Record<string, unknown>;
  const { key, ...rest } = dev;
  assert.deepEqual(rest, JSON.parse(source));
  assert.equal(key, readFileSync(join(ROOT, "keys", "dev-key.pub.b64"), "utf8").trim());
});

test("the dev key maps to the dev extension id", () => {
  const dev = JSON.parse(read("dev", "manifest.json")) as { key: string };
  assert.equal(extensionIdFromKey(dev.key), DEV_EXTENSION_ID);
});

test("bundles are readable: names are not mangled and the channel is baked in", () => {
  for (const variant of ["store", "dev"]) {
    const sw = read(variant, "sw.js");
    assert.match(sw, /function extractPage\(/);
    assert.match(sw, /var Link = class \{/);
    assert.match(sw, /function createController\(/);
    assert.doesNotMatch(sw, /__SPEEDWAVE_CHANNEL__/);
    assert.match(sw, new RegExp(`channel: "${variant}"`));
    assert.ok(sw.split("\n").length > 500, "bundle looks minified");
  }
});

test("bundles have no remote code, network APIs or HTML sinks", () => {
  for (const variant of ["store", "dev"]) {
    for (const file of ["sw.js", "panel.js"]) {
      const text = read(variant, file);
      for (const [name, pattern] of FORBIDDEN) {
        assert.doesNotMatch(text, pattern, `${name} in ${variant}/${file}`);
      }
    }
  }
});

test("the page-world text fingerprint is built from a self-contained function that runs with no bundle scope", () => {
  for (const variant of ["store", "dev"]) {
    const sw = read(variant, "sw.js");
    const template = /var TEXT_FINGERPRINT = `(function \(\) \{\n {2}return \(\$\{(\w+)\.toString\(\)\}\)\(this\.textContent \?\? ""\);\n\})`;/.exec(sw);
    assert.ok(template, variant);
    const [, body = "", name = ""] = template;
    const source = new RegExp(`^function ${name}\\(text\\) \\{\\n[\\s\\S]*?\\n\\}$`, "m").exec(sw)?.[0] ?? "";
    assert.doesNotMatch(source, /\b(import|require|__\w+)\b/, variant);
    const page = new Function(`return ${body.replace(`\${${name}.toString()}`, source)}`)() as (this: { textContent: string }) => unknown;
    assert.equal(page.call({ textContent: "foobar" }), "6:3214735720", variant);
  }
});

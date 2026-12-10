import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";
import { ROOT } from "./support/source.ts";

const manifest = JSON.parse(readFileSync(join(ROOT, "public", "manifest.json"), "utf8")) as Record<string, unknown>;

test("permissions are exactly the stage 1 set", () => {
  assert.deepEqual(manifest["permissions"], [
    "debugger",
    "nativeMessaging",
    "storage",
    "tabGroups",
    "sidePanel",
    "alarms",
    "downloads",
  ]);
  assert.ok(!(manifest["permissions"] as string[]).includes("tabs"));
});

test("no host access, content scripts, web accessible resources or optional permissions", () => {
  for (const key of [
    "host_permissions",
    "optional_host_permissions",
    "optional_permissions",
    "content_scripts",
    "web_accessible_resources",
    "key",
    "update_url",
  ]) {
    assert.ok(!Object.hasOwn(manifest, key), key);
  }
});

test("incognito, external connections, version floor, background and CSP are pinned", () => {
  assert.equal(manifest["manifest_version"], 3);
  assert.equal(manifest["incognito"], "not_allowed");
  assert.deepEqual(manifest["externally_connectable"], { ids: [] });
  assert.equal(manifest["minimum_chrome_version"], "142");
  assert.deepEqual(manifest["background"], { service_worker: "sw.js", type: "module" });
  assert.deepEqual(manifest["side_panel"], { default_path: "panel.html" });
  assert.deepEqual(manifest["content_security_policy"], {
    extension_pages:
      "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self'; font-src 'self'; connect-src 'none'; object-src 'none'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'; require-trusted-types-for 'script'; trusted-types 'none'",
  });
});

test("name and description come from both locales", () => {
  assert.equal(manifest["name"], "__MSG_extName__");
  assert.equal(manifest["description"], "__MSG_extDescription__");
  for (const locale of ["en", "pl"]) {
    const messages = JSON.parse(readFileSync(join(ROOT, "public", "_locales", locale, "messages.json"), "utf8")) as Record<
      string,
      { message: string }
    >;
    assert.ok(messages["extName"]?.message);
    assert.ok(messages["extDescription"]?.message);
    assert.ok((messages["extDescription"]?.message.length ?? 0) <= 132, "description over the 132-character limit");
  }
});

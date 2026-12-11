import { readdirSync, readFileSync, statSync } from "node:fs";
import { join, relative } from "node:path";
import { fileURLToPath } from "node:url";

export const ROOT = fileURLToPath(new URL("../..", import.meta.url));

export function filesUnder(dir: string, extensions: string[]): string[] {
  const out: string[] = [];
  for (const name of readdirSync(dir)) {
    const path = join(dir, name);
    if (statSync(path).isDirectory()) {
      out.push(...filesUnder(path, extensions));
    } else if (extensions.some((ext) => name.endsWith(ext))) {
      out.push(path);
    }
  }
  return out.sort();
}

export function sourceFiles(): { path: string; text: string }[] {
  return filesUnder(join(ROOT, "src"), [".ts"]).map((path) => ({
    path: relative(ROOT, path),
    text: readFileSync(path, "utf8"),
  }));
}

export const FORBIDDEN: [string, RegExp][] = [
  ["fetch", /\bfetch\b/],
  ["XMLHttpRequest", /\bXMLHttpRequest\b/],
  ["WebSocket", /\bWebSocket\b/],
  ["EventSource", /\bEventSource\b/],
  ["importScripts", /\bimportScripts\b/],
  ["eval", /\beval\s*\(/],
  ["new Function", /\bnew\s+Function\b/],
  ["Function constructor call", /\bFunction\s*\(/],
  ["dynamic import", /\bimport\s*\(/],
  ["innerHTML", /\binnerHTML\b/],
  ["outerHTML", /\bouterHTML\b/],
  ["insertAdjacentHTML", /\binsertAdjacentHTML\b/],
  ["document.write", /\bdocument\s*\.\s*write(ln)?\b/],
  ["chrome.tabs.update", /\btabs\s*\.\s*update\b/],
  ["chrome.tabs.create", /\btabs\s*\.\s*create\b/],
  ["chrome.windows.create", /\bwindows\s*\.\s*create\b/],
  ["chrome.scripting", /\bscripting\b/],
  ["DOM.getDocument", /DOM\.getDocument/],
];

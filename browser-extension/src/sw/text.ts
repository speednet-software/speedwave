import { webOrigin } from "./origin.ts";

export const MAX_TEXT_LENGTH = 48_000;

const SKIPPED_ELEMENTS = new Set(["SCRIPT", "STYLE", "NOSCRIPT", "TEMPLATE", "INPUT", "TEXTAREA", "SELECT"]);
const TEXT_NODE = 3;

export interface PageText {
  origin: string | null;
  text: string;
}

function numbers(value: unknown): number[] {
  return Array.isArray(value) && value.every((n) => typeof n === "number") ? value : [];
}

function field(value: unknown, key: string): unknown {
  return typeof value === "object" && value !== null ? (value as Record<string, unknown>)[key] : undefined;
}

function documentText(doc: unknown, strings: string[]): string[] {
  const nodes = field(doc, "nodes");
  const parentIndex = numbers(field(nodes, "parentIndex"));
  const nodeType = numbers(field(nodes, "nodeType"));
  const nodeName = numbers(field(nodes, "nodeName"));
  const nodeValue = numbers(field(nodes, "nodeValue"));
  const rendered = new Set(numbers(field(field(doc, "layout"), "nodeIndex")));
  const skipped: boolean[] = [];
  const parts: string[] = [];
  for (let i = 0; i < nodeType.length; i++) {
    const parent = parentIndex[i] ?? -1;
    const name = (strings[nodeName[i] ?? -1] ?? "").toUpperCase();
    skipped[i] = SKIPPED_ELEMENTS.has(name) || (parent >= 0 && parent < i && skipped[parent] === true);
    if (nodeType[i] === TEXT_NODE && !skipped[i] && rendered.has(i)) {
      const text = strings[nodeValue[i] ?? -1];
      if (text !== undefined && text.trim() !== "") {
        parts.push(text);
      }
    }
  }
  return parts;
}

function truncate(text: string, max: number): string {
  if (text.length <= max) {
    return text;
  }
  const cut = text.slice(0, max);
  const last = cut.charCodeAt(cut.length - 1);
  return last >= 0xd800 && last <= 0xdbff ? cut.slice(0, -1) : cut;
}

export function extractVisibleText(snapshot: unknown): PageText {
  const strings = field(snapshot, "strings");
  const documents = field(snapshot, "documents");
  if (!Array.isArray(strings) || !strings.every((s) => typeof s === "string") || !Array.isArray(documents)) {
    throw new Error("unexpected DOMSnapshot shape");
  }
  const urlOf = (doc: unknown): string => {
    const index = field(doc, "documentURL");
    return typeof index === "number" ? (strings[index] ?? "") : "";
  };
  const main: unknown = documents[0];
  if (main === undefined) {
    return { origin: null, text: "" };
  }
  const origin = webOrigin(urlOf(main));
  const parts = documents
    .filter((doc) => doc === main || (origin !== null && webOrigin(urlOf(doc)) === origin))
    .flatMap((doc) => documentText(doc, strings));
  const text = parts.join(" ").replace(/\s+/g, " ").trim().toWellFormed();
  return { origin, text: truncate(text, MAX_TEXT_LENGTH) };
}

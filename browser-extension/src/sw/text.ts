import { webOrigin } from "./origin.ts";
import type { SkippedFrame } from "./protocol.ts";
import { ELEMENT_BOUNDARY, redactSecrets } from "./secrets.ts";
import { field } from "./unknown.ts";

const SKIPPED_ELEMENTS = new Set(["SCRIPT", "STYLE", "NOSCRIPT", "TEMPLATE", "INPUT", "TEXTAREA", "SELECT"]);
const BLOCK_ELEMENTS = new Set([
  "P",
  "DIV",
  "LI",
  "UL",
  "OL",
  "TABLE",
  "TR",
  "SECTION",
  "ARTICLE",
  "HEADER",
  "FOOTER",
  "NAV",
  "MAIN",
  "ASIDE",
  "BLOCKQUOTE",
  "PRE",
  "FORM",
  "FIGURE",
  "DL",
  "DT",
  "DD",
  "HR",
  "BR",
  "H1",
  "H2",
  "H3",
  "H4",
  "H5",
  "H6",
  "DETAILS",
  "SUMMARY",
  "FIELDSET",
  "LEGEND",
  "FIGCAPTION",
  "ADDRESS",
  "DIALOG",
]);
const CELL_ELEMENTS = new Set(["TD", "TH"]);
const HEADING = /^H([1-6])$/;
const WEB_URL = /^https?:\/\//i;
const INHERITING_URL = /^about:(blank|srcdoc)([?#]|$)/;
const TEXT_NODE = 3;
const SPACE = " \\t\\r\\n\\f";
const SPACES = new RegExp(`[${SPACE}]+`, "g");
const LINE_SPACES = /[ \t\r\f]+/g;
const HAS_SPACE = new RegExp(`[${SPACE}]`);
const EDGES = new RegExp(`^[${SPACE}${ELEMENT_BOUNDARY}]+|[${SPACE}${ELEMENT_BOUNDARY}]+$`, "g");
const BOUNDARY_RUN = new RegExp(`[${SPACE}${ELEMENT_BOUNDARY}]*${ELEMENT_BOUNDARY}[${SPACE}${ELEMENT_BOUNDARY}]*`, "g");

export interface FrameCapture {
  snapshot: unknown;
  url: string | null;
}

export interface PageExtract {
  origin: string | null;
  text: string;
  skippedFrames: SkippedFrame[];
  links: number[];
}

export interface Snapshot {
  strings: string[];
  documents: unknown[];
}

export function numbers(value: unknown): number[] {
  return Array.isArray(value) && value.every((n) => typeof n === "number") ? value : [];
}

export function stringAt(strings: string[], index: unknown): string {
  return typeof index === "number" ? (strings[index] ?? "") : "";
}

function rare(doc: unknown, key: string): Map<number, number> {
  const data = field(field(doc, "nodes"), key);
  const index = numbers(field(data, "index"));
  const value = numbers(field(data, "value"));
  return new Map(index.map((node, i) => [node, value[i] ?? -1]));
}

export function asSnapshot(value: unknown): Snapshot {
  const strings = field(value, "strings");
  const documents = field(value, "documents");
  if (!Array.isArray(strings) || !strings.every((s) => typeof s === "string") || !Array.isArray(documents)) {
    throw new Error("unexpected DOMSnapshot shape");
  }
  return { strings, documents };
}

function dropBoundariesAtSpaces(text: string): string {
  return text.replace(BOUNDARY_RUN, (run) => (HAS_SPACE.test(run) ? run.replaceAll(ELEMENT_BOUNDARY, "") : ELEMENT_BOUNDARY));
}

function trimLine(line: string): string {
  return line.replace(EDGES, "");
}

class TextWriter {
  private readonly buffers: string[][] = [[]];

  private get top(): string[] {
    return this.buffers[this.buffers.length - 1] ?? [];
  }

  text(value: string): void {
    this.top.push(value);
  }

  boundary(): void {
    this.top.push(ELEMENT_BOUNDARY);
  }

  lineBreak(): void {
    this.top.push("\n");
  }

  openLink(): void {
    this.buffers.push([]);
  }

  closeLink(ref: string): boolean {
    const inner = dropBoundariesAtSpaces((this.buffers.pop() ?? []).join("")).replace(SPACES, " ");
    const label = trimLine(inner);
    if (label !== "") {
      this.top.push(inner.startsWith(" ") ? " " : "", `[${label}](${ref})`, inner.endsWith(" ") ? " " : "");
    }
    return label !== "";
  }

  finish(): string {
    while (this.buffers.length > 1) {
      const inner = this.buffers.pop() ?? [];
      this.top.push(...inner);
    }
    return dropBoundariesAtSpaces(this.top.join(""))
      .replace(LINE_SPACES, " ")
      .split("\n")
      .map(trimLine)
      .filter((line) => line !== "" && !/^(#{1,6}|-)$/.test(line))
      .join("\n");
  }
}

export function attributeValue(attributes: unknown, strings: string[], name: string): string | null {
  const pairs = numbers(attributes);
  for (let i = 0; i + 1 < pairs.length; i += 2) {
    if ((strings[pairs[i] ?? -1] ?? "").toLowerCase() === name) {
      return strings[pairs[i + 1] ?? -1] ?? "";
    }
  }
  return null;
}

function documentText(doc: unknown, strings: string[], refPrefix: string, links: number[] | null): string {
  const nodes = field(doc, "nodes");
  const parentIndex = numbers(field(nodes, "parentIndex"));
  const nodeType = numbers(field(nodes, "nodeType"));
  const nodeName = numbers(field(nodes, "nodeName"));
  const nodeValue = numbers(field(nodes, "nodeValue"));
  const backendNodeId = numbers(field(nodes, "backendNodeId"));
  const attributes = field(nodes, "attributes");
  const originUrl = rare(doc, "originURL");
  const rendered = new Set(numbers(field(field(doc, "layout"), "nodeIndex")));
  const writer = new TextWriter();
  const skipped: boolean[] = [];
  const inPre: boolean[] = [];
  const open: { index: number; close: () => void }[] = [];

  for (let i = 0; i < nodeType.length; i++) {
    const parent = parentIndex[i] ?? -1;
    while (open.length > 0 && open[open.length - 1]?.index !== parent) {
      open.pop()?.close();
    }
    const name = (strings[nodeName[i] ?? -1] ?? "").toUpperCase();
    const origin = originUrl.get(i);
    const parentSkipped = parent >= 0 && parent < i && skipped[parent] === true;
    skipped[i] =
      parentSkipped || SKIPPED_ELEMENTS.has(name) || (origin !== undefined && !WEB_URL.test(strings[origin] ?? ""));
    inPre[i] = name === "PRE" || (parent >= 0 && parent < i && inPre[parent] === true);
    if (skipped[i]) {
      open.push({ index: i, close: () => undefined });
      continue;
    }
    if (nodeType[i] === TEXT_NODE) {
      const value = strings[nodeValue[i] ?? -1];
      if (value !== undefined && rendered.has(i)) {
        writer.text(inPre[i] ? value.replace(LINE_SPACES, " ") : value.replace(SPACES, " "));
      }
      open.push({ index: i, close: () => undefined });
      continue;
    }
    writer.boundary();
    const closers: (() => void)[] = [];
    const heading = HEADING.exec(name);
    if (BLOCK_ELEMENTS.has(name)) {
      writer.lineBreak();
      closers.push(() => writer.lineBreak());
    } else if (CELL_ELEMENTS.has(name)) {
      writer.text(" ");
      closers.push(() => writer.text(" "));
    }
    if (heading !== null) {
      writer.text(`${"#".repeat(Number(heading[1]))} `);
    } else if (name === "LI") {
      writer.text("- ");
    }
    const id = backendNodeId[i];
    if (name === "A" && id !== undefined && attributeValue(Array.isArray(attributes) ? attributes[i] : undefined, strings, "href") !== null) {
      writer.openLink();
      closers.unshift(() => {
        if (writer.closeLink(`#${refPrefix}e${id}`)) {
          links?.push(id);
        }
      });
    }
    closers.push(() => writer.boundary());
    open.push({ index: i, close: () => closers.forEach((close) => close()) });
  }
  while (open.length > 0) {
    open.pop()?.close();
  }
  return writer.finish();
}

function documentOrigins(snapshot: Snapshot): (string | null)[] {
  const holder = new Map<number, number>();
  snapshot.documents.forEach((doc, index) => {
    for (const content of rare(doc, "contentDocumentIndex").values()) {
      holder.set(content, index);
    }
  });
  const resolved = new Map<number, string | null>();
  const originOf = (index: number, seen: Set<number>): string | null => {
    const known = resolved.get(index);
    if (known !== undefined) {
      return known;
    }
    const url = stringAt(snapshot.strings, field(snapshot.documents[index], "documentURL"));
    let origin: string | null;
    if (INHERITING_URL.test(url)) {
      const parent = holder.get(index);
      origin = parent === undefined || seen.has(parent) ? null : originOf(parent, seen.add(index));
    } else {
      origin = webOrigin(url);
    }
    resolved.set(index, origin);
    return origin;
  };
  return snapshot.documents.map((_, index) => originOf(index, new Set()));
}

export function mainDocumentOrigin(snapshot: unknown): string | null {
  let parsed: Snapshot;
  try {
    parsed = asSnapshot(snapshot);
  } catch {
    return null;
  }
  return documentOrigins(parsed)[0] ?? null;
}

export function extractPage(
  captures: readonly FrameCapture[],
  adFrames: ReadonlySet<string>,
  allowsFrame: (origin: string) => boolean = () => false,
): PageExtract {
  const [main, ...children] = captures;
  const tabSnapshot = asSnapshot(main?.snapshot);
  const pageOrigin = mainDocumentOrigin(tabSnapshot);
  if (pageOrigin === null) {
    return { origin: null, text: "", skippedFrames: [], links: [] };
  }
  const isAllowed = (origin: string | null): boolean => origin === pageOrigin || (origin !== null && allowsFrame(origin));
  const links: number[] = [];
  const sections: string[] = [];
  const skippedFrames: SkippedFrame[] = [];
  const seenFrames = new Set<string>();
  let section = 0;

  const readSnapshot = (snapshot: Snapshot, child: boolean): void => {
    const origins = documentOrigins(snapshot);
    snapshot.documents.forEach((doc, index) => {
      const frameId = stringAt(snapshot.strings, field(doc, "frameId"));
      if (frameId !== "") {
        if (seenFrames.has(frameId)) {
          return;
        }
        seenFrames.add(frameId);
      }
      const origin = origins[index] ?? null;
      if (adFrames.has(frameId)) {
        skippedFrames.push({ origin, reason: "ad" });
        return;
      }
      if (!isAllowed(origin)) {
        skippedFrames.push({ origin, reason: "origin_not_allowed" });
        return;
      }
      const first = !child && index === 0;
      const text = documentText(doc, snapshot.strings, first ? "" : `f${section + 1}`, first ? links : null);
      if (text === "") {
        return;
      }
      if (first) {
        sections.push(text);
      } else {
        section += 1;
        sections.push(`[Frame ${section}: ${origin}]\n${text}`);
      }
    });
  };

  readSnapshot(tabSnapshot, false);
  for (const capture of children) {
    let snapshot: Snapshot | null = null;
    try {
      snapshot = capture.snapshot === null ? null : asSnapshot(capture.snapshot);
    } catch {
      snapshot = null;
    }
    if (snapshot === null) {
      skippedFrames.push({ origin: capture.url === null ? null : webOrigin(capture.url), reason: "unavailable" });
    } else {
      readSnapshot(snapshot, true);
    }
  }
  return { origin: pageOrigin, text: redactSecrets(sections.join("\n").toWellFormed()), skippedFrames, links };
}

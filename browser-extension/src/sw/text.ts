import { fieldKey, type ElementBook } from "./elements.ts";
import { webOrigin } from "./origin.ts";
import { FrameScope } from "./frame-scope.ts";
import type { SkippedFrame } from "./protocol.ts";
import { ELEMENT_BOUNDARY, redactSecrets } from "./secrets.ts";
import { DocView, SPACE, SPACES, TEXT_NODE } from "./doc-view.ts";
import { asSnapshot, documentOrigins, numbers, rare, stringAt, type Snapshot } from "./snapshot.ts";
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
const FIELD_ELEMENTS = new Set(["INPUT", "TEXTAREA", "SELECT"]);
const BUTTON_INPUTS = new Set(["submit", "button", "reset", "image"]);
const HEADING = /^H([1-6])$/;
const WEB_URL = /^https?:\/\//i;
const LINE_SPACES = /[ \t\r\f]+/g;
const HAS_SPACE = new RegExp(`[${SPACE}]`);
const EDGES = new RegExp(`^[${SPACE}${ELEMENT_BOUNDARY}]+|[${SPACE}${ELEMENT_BOUNDARY}]+$`, "g");
const BOUNDARY_RUN = new RegExp(`[${SPACE}${ELEMENT_BOUNDARY}]*${ELEMENT_BOUNDARY}[${SPACE}${ELEMENT_BOUNDARY}]*`, "g");

export interface FrameCapture {
  snapshot: unknown;
  url: string | null;
  frame?: string;
}

export interface PageExtract {
  origin: string | null;
  text: string;
  skippedFrames: SkippedFrame[];
  links: number[];
  frameOrigins: string[];
  passwords: string[];
}

interface DocRefs {
  link(node: number): string | null;
  element: ((node: number) => string | null) | null;
  password(node: number): void;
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

  closeLink(ref: () => string | null, fallback: () => string, state = ""): void {
    const inner = dropBoundariesAtSpaces((this.buffers.pop() ?? []).join("")).replace(SPACES, " ");
    const label = trimLine(inner) || fallback();
    if (label === "") {
      return;
    }
    const target = ref();
    const shown = `${target === null ? label : `[${label}](${target})`}${state}`;
    this.top.push(inner.startsWith(" ") ? " " : "", shown, inner.endsWith(" ") ? " " : "");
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

function documentText(doc: unknown, strings: string[], refs: DocRefs): string {
  const nodes = field(doc, "nodes");
  const parentIndex = numbers(field(nodes, "parentIndex"));
  const nodeType = numbers(field(nodes, "nodeType"));
  const nodeName = numbers(field(nodes, "nodeName"));
  const nodeValue = numbers(field(nodes, "nodeValue"));
  const backendNodeId = numbers(field(nodes, "backendNodeId"));
  const originUrl = rare(doc, "originURL");
  const rendered = new Set(numbers(field(field(doc, "layout"), "nodeIndex")));
  const view = new DocView(doc, strings, rendered);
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
    const id = backendNodeId[i];
    const parentSkipped = parent >= 0 && parent < i && skipped[parent] === true;
    const foreign = origin !== undefined && !WEB_URL.test(strings[origin] ?? "");
    if (!parentSkipped && !foreign && name === "INPUT" && id !== undefined && view.inputType(i) === "password") {
      refs.password(id);
    }
    if (!parentSkipped && !foreign && refs.element !== null && id !== undefined && rendered.has(i) && FIELD_ELEMENTS.has(name)) {
      writeField(writer, view, i, name, refs.element(id));
      skipped[i] = true;
      open.push({ index: i, close: () => undefined });
      continue;
    }
    skipped[i] = parentSkipped || SKIPPED_ELEMENTS.has(name) || foreign;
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
    const element = refs.element;
    const state = element === null ? "" : stateText(view, i);
    if (name === "A" && id !== undefined && view.attribute(i, "href") !== null && view.showsAnything(i)) {
      writer.openLink();
      closers.unshift(() =>
        writer.closeLink(
          () => refs.link(id),
          () => (element === null ? "" : view.linkName(i)),
          state,
        ),
      );
    } else if (element !== null && id !== undefined && rendered.has(i) && view.interactive(i, name)) {
      writer.openLink();
      closers.unshift(() => writer.closeLink(() => element(id), () => view.fallbackLabel(i, name), state));
    }
    closers.push(() => writer.boundary());
    open.push({ index: i, close: () => closers.forEach((close) => close()) });
  }
  while (open.length > 0) {
    open.pop()?.close();
  }
  return writer.finish();
}

function writeField(writer: TextWriter, view: DocView, index: number, name: string, ref: string | null): void {
  const type = view.inputType(index);
  const button = name === "INPUT" && type !== null && BUTTON_INPUTS.has(type);
  const label = button ? view.fallbackLabel(index, name) : view.fieldLabel(index, name);
  const shown = ref === null ? label : `[${label}](${ref})`;
  writer.boundary();
  writer.text(button ? ` ${shown} ` : ` field ${shown}${stateText(view, index)}${name === "SELECT" ? view.optionList(index) : ""} `);
  writer.boundary();
}

function stateText(view: DocView, index: number): string {
  return view
    .controlStates(index)
    .map((state) => ` (${state})`)
    .join("");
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
  book: ElementBook | null = null,
): PageExtract {
  const [main, ...children] = captures;
  const tabSnapshot = asSnapshot(main?.snapshot);
  const pageOrigin = mainDocumentOrigin(tabSnapshot);
  if (pageOrigin === null) {
    return { origin: null, text: "", skippedFrames: [], links: [], frameOrigins: [], passwords: [] };
  }
  const scope = new FrameScope(pageOrigin, adFrames, allowsFrame);
  const links: number[] = [];
  const passwords: string[] = [];
  const sections: string[] = [];
  const skippedFrames: SkippedFrame[] = [];
  const seenFrames = new Set<string>();
  let section = 0;

  const refsFor = (frame: string | null, first: boolean): DocRefs => {
    const password = (node: number): void => {
      passwords.push(fieldKey(frame, node));
    };
    if (book === null) {
      const prefix = first ? "" : `f${section + 1}`;
      return {
        link: (node) => {
          if (first) {
            links.push(node);
          }
          return `#${prefix}e${node}`;
        },
        element: null,
        password,
      };
    }
    const ref = (node: number, link: boolean): string | null => {
      const given = book.refFor(frame, node, link);
      return given === null ? null : `#e${given}`;
    };
    return { link: (node) => ref(node, first), element: (node) => ref(node, false), password };
  };

  const readSnapshot = (snapshot: Snapshot, frame: string | null): void => {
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
      const refusal = scope.refusal(frameId, origin);
      if (refusal !== null) {
        skippedFrames.push({ origin, reason: refusal });
        return;
      }
      const first = frame === null && index === 0;
      const text = documentText(doc, snapshot.strings, refsFor(frame, first));
      if (text === "") {
        return;
      }
      scope.admit(origin);
      if (first) {
        sections.push(text);
      } else {
        section += 1;
        sections.push(`[Frame ${section}: ${origin}]\n${text}`);
      }
    });
  };

  readSnapshot(tabSnapshot, null);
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
      readSnapshot(snapshot, capture.frame ?? `child:${children.indexOf(capture)}`);
    }
  }
  const text = redactSecrets(sections.join("\n").toWellFormed());
  return { origin: pageOrigin, text, skippedFrames, links, frameOrigins: scope.origins, passwords };
}

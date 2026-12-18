import { fieldKey, type ElementBook } from "./elements.ts";
import { webOrigin } from "./origin.ts";
import { MAX_FRAME_ORIGINS, type SkippedFrame } from "./protocol.ts";
import { ELEMENT_BOUNDARY, redactSecrets } from "./secrets.ts";
import { asSnapshot, attributeValue, numbers, stringAt, type Snapshot } from "./snapshot.ts";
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
const INTERACTIVE_ELEMENTS = new Set(["BUTTON", "SUMMARY"]);
const INTERACTIVE_ROLES = new Set([
  "button",
  "link",
  "checkbox",
  "radio",
  "tab",
  "menuitem",
  "menuitemcheckbox",
  "menuitemradio",
  "option",
  "switch",
  "textbox",
  "searchbox",
  "combobox",
  "listbox",
  "slider",
  "spinbutton",
  "treeitem",
  "gridcell",
]);
const EDITABLE = new Set(["", "true", "plaintext-only"]);
const MAX_LABEL_CHARS = 200;
const MAX_LISTED_OPTIONS = 50;
const MAX_OPTION_LABEL_CHARS = 100;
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

function rare(doc: unknown, key: string): Map<number, number> {
  const data = field(field(doc, "nodes"), key);
  const index = numbers(field(data, "index"));
  const value = numbers(field(data, "value"));
  return new Map(index.map((node, i) => [node, value[i] ?? -1]));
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

  closeLink(ref: () => string | null, fallback = ""): void {
    const inner = dropBoundariesAtSpaces((this.buffers.pop() ?? []).join("")).replace(SPACES, " ");
    const label = trimLine(inner) || fallback;
    if (label === "") {
      return;
    }
    const target = ref();
    const shown = target === null ? label : `[${label}](${target})`;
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
    if (name === "A" && id !== undefined && view.attribute(i, "href") !== null) {
      writer.openLink();
      closers.unshift(() => writer.closeLink(() => refs.link(id), element === null ? "" : view.fallbackLabel(i, name)));
    } else if (element !== null && id !== undefined && rendered.has(i) && view.interactive(i, name)) {
      writer.openLink();
      closers.unshift(() => writer.closeLink(() => element(id), view.fallbackLabel(i, name)));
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
  writer.text(button ? ` ${shown} ` : ` field ${shown}${name === "SELECT" ? view.optionList(index) : ""} `);
  writer.boundary();
}

class DocView {
  private readonly strings: string[];
  private readonly rendered: ReadonlySet<number>;
  private readonly names: number[];
  private readonly types: number[];
  private readonly values: number[];
  private readonly parents: number[];
  private readonly attributes: unknown;
  private children: number[][] | null = null;
  private ids: Map<string, number> | null = null;
  private labels: Map<string, number> | null = null;

  constructor(doc: unknown, strings: string[], rendered: ReadonlySet<number>) {
    const nodes = field(doc, "nodes");
    this.strings = strings;
    this.rendered = rendered;
    this.names = numbers(field(nodes, "nodeName"));
    this.types = numbers(field(nodes, "nodeType"));
    this.values = numbers(field(nodes, "nodeValue"));
    this.parents = numbers(field(nodes, "parentIndex"));
    this.attributes = field(nodes, "attributes");
  }

  attribute(index: number, name: string): string | null {
    return attributeValue(Array.isArray(this.attributes) ? this.attributes[index] : undefined, this.strings, name);
  }

  inputType(index: number): string | null {
    return this.attribute(index, "type")?.toLowerCase() ?? null;
  }

  interactive(index: number, name: string): boolean {
    const role = this.attribute(index, "role")?.toLowerCase() ?? "";
    const editable = this.attribute(index, "contenteditable");
    return (
      INTERACTIVE_ELEMENTS.has(name) ||
      INTERACTIVE_ROLES.has(role) ||
      (editable !== null && EDITABLE.has(editable.toLowerCase())) ||
      this.attribute(index, "onclick") !== null
    );
  }

  fallbackLabel(index: number, name: string): string {
    return (
      this.firstOf(index, ["aria-label", "title", "value", "alt"]) ??
      this.attribute(index, "role") ??
      name.toLowerCase()
    );
  }

  fieldLabel(index: number, name: string): string {
    const labelledBy = this.attribute(index, "aria-labelledby");
    const byIds = labelledBy === null ? "" : this.short(labelledBy.split(/\s+/).map((id) => this.textOf(this.idIndex().get(id))).join(" "));
    const id = this.attribute(index, "id");
    const forId = id === null ? undefined : this.labelIndex().get(id);
    return (
      (byIds || null) ??
      this.firstOf(index, ["aria-label"]) ??
      (this.short(this.textOf(forId)) || null) ??
      (this.short(this.textOf(this.enclosingLabel(index))) || null) ??
      this.firstOf(index, ["placeholder", "title", "name"]) ??
      this.inputType(index) ??
      name.toLowerCase()
    );
  }

  optionList(index: number): string {
    const options = this.descendants(index)
      .filter((i) => this.nameOf(i) === "OPTION")
      .map((i) => this.short(this.allText(i)).slice(0, MAX_OPTION_LABEL_CHARS))
      .filter((label) => label !== "");
    if (options.length === 0) {
      return "";
    }
    const listed = options.slice(0, MAX_LISTED_OPTIONS).join(" | ");
    return ` (options: ${listed}${options.length > MAX_LISTED_OPTIONS ? " | ..." : ""})`;
  }

  private firstOf(index: number, names: readonly string[]): string | null {
    for (const name of names) {
      const value = this.short(this.attribute(index, name) ?? "");
      if (value !== "") {
        return value;
      }
    }
    return null;
  }

  private short(text: string): string {
    return text.replace(SPACES, " ").trim().slice(0, MAX_LABEL_CHARS);
  }

  private nameOf(index: number): string {
    return (this.strings[this.names[index] ?? -1] ?? "").toUpperCase();
  }

  private textOf(index: number | undefined): string {
    if (index === undefined) {
      return "";
    }
    return this.descendants(index)
      .filter((i) => this.types[i] === TEXT_NODE && this.rendered.has(i))
      .map((i) => this.strings[this.values[i] ?? -1] ?? "")
      .join(" ");
  }

  private allText(index: number): string {
    return this.descendants(index)
      .filter((i) => this.types[i] === TEXT_NODE)
      .map((i) => this.strings[this.values[i] ?? -1] ?? "")
      .join(" ");
  }

  private enclosingLabel(index: number): number | undefined {
    for (let at = this.parents[index] ?? -1; at >= 0; at = this.parents[at] ?? -1) {
      if (this.nameOf(at) === "LABEL") {
        return at;
      }
    }
    return undefined;
  }

  private descendants(index: number): number[] {
    const children = this.childLists();
    const out: number[] = [];
    const stack = [...(children[index] ?? [])].reverse();
    for (let next = stack.pop(); next !== undefined; next = stack.pop()) {
      out.push(next);
      stack.push(...[...(children[next] ?? [])].reverse());
    }
    return out;
  }

  private childLists(): number[][] {
    if (this.children === null) {
      const lists: number[][] = this.parents.map(() => []);
      this.parents.forEach((parent, i) => lists[parent]?.push(i));
      this.children = lists;
    }
    return this.children;
  }

  private idIndex(): Map<string, number> {
    this.ids ??= this.indexBy("id", () => true);
    return this.ids;
  }

  private labelIndex(): Map<string, number> {
    this.labels ??= this.indexBy("for", (i) => this.nameOf(i) === "LABEL");
    return this.labels;
  }

  private indexBy(attribute: string, keep: (index: number) => boolean): Map<string, number> {
    const found = new Map<string, number>();
    this.names.forEach((_, i) => {
      const value = this.attribute(i, attribute);
      if (value !== null && keep(i) && !found.has(value)) {
        found.set(value, i);
      }
    });
    return found;
  }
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
  book: ElementBook | null = null,
): PageExtract {
  const [main, ...children] = captures;
  const tabSnapshot = asSnapshot(main?.snapshot);
  const pageOrigin = mainDocumentOrigin(tabSnapshot);
  if (pageOrigin === null) {
    return { origin: null, text: "", skippedFrames: [], links: [], frameOrigins: [], passwords: [] };
  }
  const frameOrigins: string[] = [];
  const isAllowed = (origin: string | null): boolean =>
    origin === pageOrigin ||
    (origin !== null && allowsFrame(origin) && (frameOrigins.includes(origin) || frameOrigins.length < MAX_FRAME_ORIGINS));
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
      if (adFrames.has(frameId)) {
        skippedFrames.push({ origin, reason: "ad" });
        return;
      }
      if (!isAllowed(origin)) {
        skippedFrames.push({ origin, reason: "origin_not_allowed" });
        return;
      }
      const first = frame === null && index === 0;
      const text = documentText(doc, snapshot.strings, refsFor(frame, first));
      if (text === "") {
        return;
      }
      if (origin !== null && origin !== pageOrigin && !frameOrigins.includes(origin)) {
        frameOrigins.push(origin);
      }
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
  return { origin: pageOrigin, text, skippedFrames, links, frameOrigins, passwords };
}

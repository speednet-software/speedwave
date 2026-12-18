import { basisDigest } from "./basis.ts";
import { classify, type Classification, type FormContext, type FormField, type TargetNode } from "./classify.ts";
import { CdpTimeout, sendCommand, SNAPSHOT_PARAMS, type CdpTarget } from "./debugger.ts";
import { DocView } from "./doc-view.ts";
import { elementOf, fieldKey } from "./elements.ts";
import type { FrameSessions } from "./frame-sessions.ts";
import { resolveLink } from "./links.ts";
import { webOrigin } from "./origin.ts";
import type { ActionArgs, DialogKind, ErrorCode } from "./protocol.ts";
import { asSnapshot, documentOrigins, numbers, rare, stringAt, type Snapshot } from "./snapshot.ts";
import { field, numberField, stringField } from "./unknown.ts";
import type { SessionTab } from "../shared/types.ts";

export interface OpenDialog {
  sessionId: string | null;
  type: DialogKind;
  message: string;
}

export interface GatherContext {
  tab: SessionTab;
  sensitivePages: readonly string[];
  frames: FrameSessions;
  allowsFrame(origin: string): boolean;
  dialog: OpenDialog | null;
  timeoutMs(): number;
}

interface SelectOption {
  label: string;
  value: string;
  selected: boolean;
}

export interface ActionTarget {
  session: CdpTarget;
  node: number;
  tag: string;
  inputType: string | null;
  subtree: ReadonlySet<number>;
  frameId: string;
  options: SelectOption[];
}

export interface Gathered {
  classification: Classification;
  topOrigin: string;
  frameOrigin: string;
  destinationOrigin: string | null;
  basis: Uint8Array;
  target: ActionTarget | null;
  destinationUrl: string | null;
  historyEntry: number | null;
  passwords: string[];
}

interface Located {
  target: ActionTarget;
  node: TargetNode;
  form: FormContext | null;
  frameUrl: string;
  frameOrigin: string;
  linkUrl: string | null;
  nearbyText: string;
}

interface AxFacts {
  role: string;
  name: string;
  description: string;
}

class Refusal extends Error {
  readonly code: ErrorCode;

  constructor(code: ErrorCode) {
    super(code);
    this.code = code;
  }
}

const FIELD_TAGS = new Set(["INPUT", "TEXTAREA", "SELECT"]);
const NOT_FIELD_INPUTS = new Set(["hidden", "submit", "button", "reset", "image"]);
const SUBMIT_INPUTS = new Set(["submit", "image"]);
const CONTEXT_TAGS = new Set(["TR", "LI", "FORM", "DIALOG", "FIELDSET", "ARTICLE", "SECTION"]);
const CONTEXT_ROLES = new Set(["row", "listitem", "dialog", "alertdialog", "article"]);
const NAMING_ATTRIBUTES = ["id", "name", "class", "data-testid", "data-test-id", "data-qa"];
const MAX_TARGET_TEXT = 1_000;
const MAX_NEARBY_TEXT = 1_000;
const DOCUMENT_NODE = 9;

export async function gather(action: ActionArgs, context: GatherContext): Promise<Gathered | ErrorCode> {
  try {
    return await collect(action, context);
  } catch (error) {
    if (error instanceof Refusal) {
      return error.code;
    }
    return error instanceof CdpTimeout ? "TIMEOUT" : "TAB_UNAVAILABLE";
  }
}

export async function selectedLabels(target: ActionTarget, timeoutMs: number): Promise<string[] | null> {
  const snapshot = asSnapshot(await sendCommand(target.session, "DOMSnapshot.captureSnapshot", SNAPSHOT_PARAMS, timeoutMs));
  const found = findNode(snapshot, target.node);
  if (found === null) {
    return null;
  }
  const doc = snapshot.documents[found.doc];
  const nodes = field(doc, "nodes");
  const view = new DocView(doc, snapshot.strings, new Set());
  const selected = new Set(numbers(field(field(nodes, "optionSelected"), "index")));
  return view
    .descendants(found.index)
    .filter((i) => view.nameOf(i) === "OPTION" && selected.has(i))
    .map((i) => view.optionLabel(i));
}

async function collect(action: ActionArgs, context: GatherContext): Promise<Gathered> {
  if (context.dialog !== null && !("dialog_respond" in action)) {
    throw new Refusal("DIALOG_OPEN");
  }
  if ("dialog_respond" in action || "wait" in action || "close_tab" in action) {
    return pageAction(action, context);
  }
  const tabTarget: CdpTarget = { tabId: context.tab.tabId };
  const page = await capture(tabTarget, context);
  const pageUrl = stringAt(page.strings, field(page.documents[0], "documentURL"));
  const topOrigin = documentOrigins(page)[0] ?? null;
  if (topOrigin !== context.tab.origin) {
    throw new Refusal("TAB_NOT_IN_SESSION");
  }
  const passwords: string[] = [];
  let located: Located | null = null;
  if ("click" in action || "type" in action || "select" in action || "hover" in action || "upload" in action) {
    located = await locate(elementArgument(action), page, topOrigin, context, passwords);
  } else if ("press_key" in action) {
    located = await focused(page, topOrigin, context, passwords);
  }
  let destinationUrl: string | null = null;
  let historyEntry: number | null = null;
  if ("navigate" in action) {
    ({ destinationUrl, historyEntry } = await destination(action.navigate, context));
  } else if ("click" in action) {
    destinationUrl = located?.linkUrl ?? null;
  }
  const submits =
    located !== null && ("click" in action ? located.node.submitsForm : "press_key" in action && action.press_key.key === "Enter");
  const formOrigin = submits && located?.form?.actionUrl != null ? webOrigin(located.form.actionUrl) : null;
  const destinationOrigin = (destinationUrl === null ? null : webOrigin(destinationUrl)) ?? formOrigin;
  const frameOrigin = located?.frameOrigin ?? topOrigin;
  const classification = classify({
    action,
    pageUrl,
    frameUrl: located?.frameUrl ?? pageUrl,
    target: located?.node ?? null,
    form: located?.form ?? null,
    destinationUrl,
    nearbyText: located?.nearbyText ?? "",
    dialogMessage: null,
    sensitivePages: context.sensitivePages,
  });
  const basis = await basisDigest({
    classification,
    topOrigin,
    frameOrigin,
    destinationOrigin,
    target: located?.node ?? null,
    form: located?.form ?? null,
  });
  return {
    classification,
    topOrigin,
    frameOrigin,
    destinationOrigin,
    basis,
    target: located?.target ?? null,
    destinationUrl,
    historyEntry,
    passwords,
  };
}

async function pageAction(action: ActionArgs, context: GatherContext): Promise<Gathered> {
  const info = await sendCommand({ tabId: context.tab.tabId }, "Target.getTargetInfo", {}, context.timeoutMs());
  const pageUrl = stringField(field(info, "targetInfo"), "url") ?? "";
  if (webOrigin(pageUrl) !== context.tab.origin) {
    throw new Refusal("TAB_NOT_IN_SESSION");
  }
  if ("dialog_respond" in action && context.dialog === null) {
    throw new Refusal("NOT_ACTIONABLE");
  }
  const topOrigin = context.tab.origin;
  const classification = classify({
    action,
    pageUrl,
    frameUrl: pageUrl,
    target: null,
    form: null,
    destinationUrl: null,
    nearbyText: "",
    dialogMessage: context.dialog?.message ?? null,
    sensitivePages: context.sensitivePages,
  });
  const basis = await basisDigest({ classification, topOrigin, frameOrigin: topOrigin, destinationOrigin: null, target: null, form: null });
  return {
    classification,
    topOrigin,
    frameOrigin: topOrigin,
    destinationOrigin: null,
    basis,
    target: null,
    destinationUrl: null,
    historyEntry: null,
    passwords: [],
  };
}

async function capture(target: CdpTarget, context: GatherContext): Promise<Snapshot> {
  try {
    return asSnapshot(await sendCommand(target, "DOMSnapshot.captureSnapshot", SNAPSHOT_PARAMS, context.timeoutMs()));
  } catch (error) {
    if (error instanceof CdpTimeout) {
      throw error;
    }
    throw new Refusal("TAB_UNAVAILABLE");
  }
}

function elementArgument(action: ActionArgs): string {
  if ("click" in action) {
    return action.click.element;
  }
  if ("type" in action) {
    return action.type.element;
  }
  if ("select" in action) {
    return action.select.element;
  }
  if ("hover" in action) {
    return action.hover.element;
  }
  return "upload" in action ? action.upload.element : "";
}

async function locate(element: string, page: Snapshot, topOrigin: string, context: GatherContext, passwords: string[]): Promise<Located> {
  const entry = elementOf(context.tab, element);
  if (entry === null) {
    throw new Refusal("STALE_REF");
  }
  if (entry.frame === null) {
    return describe(page, { tabId: context.tab.tabId }, null, entry.node, topOrigin, context, passwords);
  }
  const session = await frameSession(entry.frame, context);
  if (session === null) {
    throw new Refusal("STALE_REF");
  }
  return describe(await capture(session, context), session, entry.frame, entry.node, topOrigin, context, passwords);
}

async function frameSession(frame: string, context: GatherContext): Promise<CdpTarget | null> {
  await context.frames.arm(context.tab.tabId, context.timeoutMs());
  const child = context.frames.list(context.tab.tabId).find((c) => c.targetId === frame);
  return child === undefined ? null : { tabId: context.tab.tabId, sessionId: child.sessionId };
}

async function focused(page: Snapshot, topOrigin: string, context: GatherContext, passwords: string[]): Promise<Located | null> {
  await context.frames.arm(context.tab.tabId, context.timeoutMs());
  const children = context.frames.list(context.tab.tabId);
  for (const child of children) {
    const session: CdpTarget = { tabId: context.tab.tabId, sessionId: child.sessionId };
    const node = await focusedNode(session, context);
    if (node !== null) {
      const snapshot = await capture(session, context);
      return describeFocused(snapshot, session, child.targetId, node, topOrigin, context, passwords);
    }
  }
  const tabTarget: CdpTarget = { tabId: context.tab.tabId };
  const node = await focusedNode(tabTarget, context);
  return node === null ? null : describeFocused(page, tabTarget, null, node, topOrigin, context, passwords);
}

async function describeFocused(
  snapshot: Snapshot,
  session: CdpTarget,
  frame: string | null,
  node: number,
  topOrigin: string,
  context: GatherContext,
  passwords: string[],
): Promise<Located | null> {
  const found = findNode(snapshot, node);
  if (found === null || numbers(field(field(snapshot.documents[found.doc], "nodes"), "nodeType"))[found.index] === DOCUMENT_NODE) {
    return null;
  }
  return describe(snapshot, session, frame, node, topOrigin, context, passwords);
}

async function focusedNode(session: CdpTarget, context: GatherContext): Promise<number | null> {
  const tree = await sendCommand(session, "Accessibility.getFullAXTree", {}, context.timeoutMs());
  const nodes = field(tree, "nodes");
  if (!Array.isArray(nodes)) {
    return null;
  }
  for (const node of nodes) {
    const role = stringField(field(node, "role"), "value");
    const id = numberField(node, "backendDOMNodeId");
    if (id !== null && role !== "RootWebArea" && field(node, "ignored") !== true && isFocused(node)) {
      return id;
    }
  }
  return null;
}

export function isFocused(axNode: unknown): boolean {
  const properties = field(axNode, "properties");
  return (
    Array.isArray(properties) && properties.some((p) => stringField(p, "name") === "focused" && field(field(p, "value"), "value") === true)
  );
}

async function describe(
  snapshot: Snapshot,
  session: CdpTarget,
  frame: string | null,
  node: number,
  topOrigin: string,
  context: GatherContext,
  passwords: string[],
): Promise<Located> {
  const found = findNode(snapshot, node);
  if (found === null) {
    throw new Refusal("STALE_REF");
  }
  const doc = snapshot.documents[found.doc];
  const frameOrigin = documentOrigins(snapshot)[found.doc] ?? null;
  if (frameOrigin === null || (frameOrigin !== topOrigin && !context.allowsFrame(frameOrigin))) {
    throw new Refusal("FRAME_OUT_OF_SCOPE");
  }
  const strings = snapshot.strings;
  const frameUrl = stringAt(strings, field(doc, "documentURL"));
  const base = stringAt(strings, field(doc, "baseURL")) || frameUrl;
  const nodes = field(doc, "nodes");
  const ids = numbers(field(nodes, "backendNodeId"));
  const view = new DocView(doc, strings, new Set(numbers(field(field(doc, "layout"), "nodeIndex"))));
  const facts = new FieldReader(doc, strings, view, ids, context.tab, frame);
  const i = found.index;
  const tag = view.nameOf(i);
  const inputType = tag === "INPUT" ? (view.inputType(i) ?? "text") : null;
  if (inputType === "password") {
    passwords.push(fieldKey(frame, node));
  }
  const ax = await axFacts(session, node, context);
  const formIndex = tag === "FORM" ? i : view.ancestor(i, (at) => view.nameOf(at) === "FORM");
  const submitsForm =
    formIndex !== null &&
    ((tag === "BUTTON" && (view.inputType(i) ?? "submit") === "submit") || (inputType !== null && SUBMIT_INPUTS.has(inputType)));
  const target: TargetNode = {
    ...facts.facts(i),
    name: ax.name,
    role: ax.role,
    description: ax.description,
    tag: tag.toLowerCase(),
    submitsForm,
    text: view.visibleText(i, MAX_TARGET_TEXT),
  };
  const linkIndex = tag === "A" ? i : view.ancestor(i, (at) => view.nameOf(at) === "A");
  const href = linkIndex === null ? null : view.attribute(linkIndex, "href");
  const around =
    view.ancestor(i, (at) => CONTEXT_TAGS.has(view.nameOf(at)) || CONTEXT_ROLES.has(view.attribute(at, "role") ?? "")) ??
    view.ancestor(i, () => true);
  return {
    target: {
      session,
      node,
      tag,
      inputType,
      subtree: new Set([node, ...view.descendants(i).map((j) => ids[j] ?? -1)]),
      frameId: stringAt(strings, field(doc, "frameId")),
      options: tag === "SELECT" ? facts.options(i) : [],
    },
    node: target,
    form: formIndex === null ? null : facts.form(formIndex, base, frameUrl),
    frameUrl,
    frameOrigin,
    linkUrl: href === null ? null : resolved(href, base),
    nearbyText: around === null ? "" : view.visibleText(around, MAX_NEARBY_TEXT),
  };
}

function findNode(snapshot: Snapshot, node: number): { doc: number; index: number } | null {
  for (let doc = 0; doc < snapshot.documents.length; doc++) {
    const index = numbers(field(field(snapshot.documents[doc], "nodes"), "backendNodeId")).indexOf(node);
    if (index !== -1) {
      return { doc, index };
    }
  }
  return null;
}

async function axFacts(session: CdpTarget, node: number, context: GatherContext): Promise<AxFacts> {
  const tree = await sendCommand(
    session,
    "Accessibility.getPartialAXTree",
    { backendNodeId: node, fetchRelatives: false },
    context.timeoutMs(),
  );
  const nodes = field(tree, "nodes");
  const own = Array.isArray(nodes) ? (nodes.find((n) => numberField(n, "backendDOMNodeId") === node) ?? nodes[0]) : undefined;
  const text = (key: string): string => stringField(field(own, key), "value") ?? "";
  return { role: text("role"), name: text("name"), description: text("description") };
}

class FieldReader {
  private readonly view: DocView;
  private readonly ids: number[];
  private readonly values: Map<number, number>;
  private readonly checked: Set<number>;
  private readonly selected: Set<number>;
  private readonly strings: string[];
  private readonly tab: SessionTab;
  private readonly frame: string | null;

  constructor(doc: unknown, strings: string[], view: DocView, ids: number[], tab: SessionTab, frame: string | null) {
    const nodes = field(doc, "nodes");
    this.view = view;
    this.ids = ids;
    this.values = rare(doc, "inputValue");
    this.checked = new Set(numbers(field(field(nodes, "inputChecked"), "index")));
    this.selected = new Set(numbers(field(field(nodes, "optionSelected"), "index")));
    this.strings = strings;
    this.tab = tab;
    this.frame = frame;
  }

  facts(index: number): Omit<FormField, "value" | "checked"> {
    const tag = this.view.nameOf(index);
    const inputType = tag === "INPUT" ? (this.view.inputType(index) ?? "text") : null;
    const node = this.ids[index] ?? -1;
    return {
      backendNodeId: node,
      name: FIELD_TAGS.has(tag) ? this.view.fieldLabel(index, tag) : "",
      inputType,
      autocomplete: this.view.attribute(index, "autocomplete"),
      attributes: NAMING_ATTRIBUTES.map((name) => this.view.attribute(index, name) ?? "")
        .filter((value) => value !== "")
        .join(" "),
      wasPassword: inputType === "password" || this.tab.passwordFields.includes(fieldKey(this.frame, node)),
    };
  }

  form(index: number, base: string, documentUrl: string): FormContext {
    const fields = this.view.descendants(index).filter((i) => this.isField(i));
    const submit = this.view.descendants(index).find((i) => this.isSubmit(i));
    return {
      method: (this.view.attribute(index, "method") ?? "get").toLowerCase(),
      actionUrl: resolved(this.view.attribute(index, "action") ?? "", base) ?? documentUrl,
      search: this.view.attribute(index, "role")?.toLowerCase() === "search" || fields.some((i) => this.view.inputType(i) === "search"),
      defaultButtonName:
        submit === undefined
          ? null
          : this.view.visibleText(submit, MAX_TARGET_TEXT) || this.view.fallbackLabel(submit, this.view.nameOf(submit)),
      fields: fields.map((i) => this.field(i)),
    };
  }

  options(index: number): SelectOption[] {
    return this.view
      .descendants(index)
      .filter((i) => this.view.nameOf(i) === "OPTION")
      .map((i) => {
        const label = this.view.optionLabel(i);
        return { label, value: this.view.attribute(i, "value") ?? label, selected: this.selected.has(i) };
      });
  }

  private field(index: number): FormField {
    const tag = this.view.nameOf(index);
    const type = this.view.inputType(index);
    const value =
      tag === "SELECT"
        ? this.options(index)
            .filter((o) => o.selected)
            .map((o) => o.value)
            .join("\n")
        : this.text(this.values.get(index));
    const checkable = tag === "INPUT" && (type === "checkbox" || type === "radio");
    return { ...this.facts(index), value, checked: checkable ? this.checked.has(index) : null };
  }

  private text(stringIndex: number | undefined): string {
    return stringIndex === undefined ? "" : stringAt(this.strings, stringIndex);
  }

  private isField(index: number): boolean {
    const tag = this.view.nameOf(index);
    return FIELD_TAGS.has(tag) && !(tag === "INPUT" && NOT_FIELD_INPUTS.has(this.view.inputType(index) ?? "text"));
  }

  private isSubmit(index: number): boolean {
    const tag = this.view.nameOf(index);
    const type = this.view.inputType(index);
    return (tag === "BUTTON" && (type ?? "submit") === "submit") || (tag === "INPUT" && type !== null && SUBMIT_INPUTS.has(type));
  }
}

async function destination(
  navigate: Extract<ActionArgs, { navigate: unknown }>["navigate"],
  context: GatherContext,
): Promise<{ destinationUrl: string | null; historyEntry: number | null }> {
  if (navigate.url !== null) {
    return { destinationUrl: navigate.url, historyEntry: null };
  }
  if (navigate.link !== null) {
    const link = await resolveLink(context.tab, navigate.link, context.timeoutMs());
    if (link.error !== null) {
      throw new Refusal(link.error);
    }
    return { destinationUrl: link.url, historyEntry: null };
  }
  const history = await sendCommand({ tabId: context.tab.tabId }, "Page.getNavigationHistory", {}, context.timeoutMs());
  const current = numberField(history, "currentIndex");
  const entries = field(history, "entries");
  const step = navigate.history === "back" ? -1 : navigate.history === "forward" ? 1 : 0;
  const entry: unknown = current === null || !Array.isArray(entries) ? undefined : entries[current + step];
  const url = stringField(entry, "url");
  const id = numberField(entry, "id");
  if (url === null || id === null) {
    throw new Refusal("NOT_ACTIONABLE");
  }
  return { destinationUrl: url, historyEntry: navigate.history === "reload" ? null : id };
}

function resolved(href: string, base: string): string | null {
  return URL.canParse(href, base) ? new URL(href, base).href : null;
}

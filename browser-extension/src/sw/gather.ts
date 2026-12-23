import type { ActionTarget, Gathered, SelectOption } from "./action-target.ts";
import { basisDigest } from "./basis.ts";
import { classify, isFieldStep, type FormContext, type FormField, type TargetNode } from "./classify.ts";
import { CDP_SERVER_ERROR, CdpFailure, cdpErrorCode, sendCommand, SNAPSHOT_PARAMS, type CdpTarget } from "./debugger.ts";
import { DocView } from "./doc-view.ts";
import { elementOf, fieldKey } from "./elements.ts";
import { focusedNodes, soleFocus } from "./focus.ts";
import type { FrameSessions } from "./frame-sessions.ts";
import type { OpenDialog } from "./page-watch.ts";
import { resolveHref, resolveLink } from "./links.ts";
import { ownerInPlace, type FrameBox, type NodeRef } from "./mask.ts";
import { webOrigin } from "./origin.ts";
import { worksFromScreenshot, type ActionArgs, type ErrorCode, type ScreenPoint } from "./protocol.ts";
import { layoutMetrics, measureView, onSite, ownedFrame, placeOnView, showsOwner, type Metrics, type PlacedPoint, type ScreenFrame } from "./screen-frame.ts";
import { actionFailure } from "./session.ts";
import { asSnapshot, documentOrigins, findNode, numbers, ownOrigin, ownsFrame, rare, stringAt, type NodeAt, type Snapshot } from "./snapshot.ts";
import { field, numberField, stringField } from "./unknown.ts";
import { charCount } from "../shared/chars.ts";
import type { SessionTab } from "../shared/types.ts";

export interface GatherContext {
  sessionId: string;
  tab: SessionTab;
  sensitivePages: readonly string[];
  frames: FrameSessions;
  allowsFrame(origin: string): boolean;
  dialog: OpenDialog | null;
  timeoutMs(): number;
  screen: { frame: ScreenFrame | null; sites: readonly string[] };
}

interface Located {
  target: ActionTarget;
  node: TargetNode;
  form: FormContext | null;
  frameUrl: string;
  frameOrigin: string;
  ownOrigin: string | null;
  linkUrl: string | null;
  nearbyText: string;
  name: string;
}

interface PointHit {
  located: Located;
  point: PlacedPoint;
  metrics: Metrics;
}

interface UnderPoint {
  at: NodeAt | null;
  owner: NodeRef | null;
  box: FrameBox | null;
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
const EDITING_KEYS: ReadonlySet<string> = new Set(["Enter", "Backspace", "Delete"]);

export async function gather(action: ActionArgs, context: GatherContext): Promise<Gathered | ErrorCode> {
  try {
    return await collect(action, context);
  } catch (error) {
    if (error instanceof Refusal) {
      return error.code;
    }
    return actionFailure(context.sessionId, context.tab, error);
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
  let hit: PointHit | null = null;
  if ("click_point" in action) {
    hit = await locatePoint(action.click_point.coordinate, page, topOrigin, context, passwords);
    located = hit.located;
  } else if ("type_focus" in action || "press_chord" in action) {
    located = await onlyFocused(page, topOrigin, context, passwords);
  } else if ("click" in action || "type" in action || "select" in action || "hover" in action || "upload" in action) {
    located = await locate(elementArgument(action), page, topOrigin, context, passwords);
  } else if ("press_key" in action) {
    located =
      action.press_key.element === null
        ? await focused(page, topOrigin, context, passwords)
        : await locate(action.press_key.element, page, topOrigin, context, passwords);
    if (located === null && EDITING_KEYS.has(action.press_key.key)) {
      throw new Refusal("NOT_ACTIONABLE");
    }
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
  if (worksFromScreenshot(action) && !isFieldStep(classification) && !onScreenSite(located, hit, context)) {
    throw new Refusal("NOT_ACTIONABLE");
  }
  const basis = await basisDigest({
    classification,
    topOrigin,
    frameOrigin,
    destinationOrigin,
    target: located?.node ?? null,
    form: located?.form ?? null,
    point: hit === null ? null : { x: hit.point.x, y: hit.point.y, metrics: hit.metrics },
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
    name: located?.name ?? "",
    role: located?.node.role ?? "",
    row: located?.nearbyText ?? "",
    fields: located?.form?.fields.map((f) => ({ name: f.name, length: charCount(f.value) })) ?? [],
    point: hit === null ? null : { x: hit.point.x, y: hit.point.y },
  };
}

async function locatePoint(coordinate: ScreenPoint, page: Snapshot, topOrigin: string, context: GatherContext, passwords: string[]): Promise<PointHit> {
  const frame = context.screen.frame;
  const view = frame === null ? null : await measureView({ tabId: context.tab.tabId }, page, context.timeoutMs());
  const point = frame === null ? null : placeOnView(frame, view, coordinate);
  if (frame === null || view === null || point === null) {
    throw new Refusal("SCREENSHOT_OUTDATED");
  }
  const located = await nodeAt(point, frame, view.metrics, page, topOrigin, context, passwords);
  return { located, point, metrics: view.metrics };
}

async function nodeAt(
  point: PlacedPoint,
  frame: ScreenFrame,
  metrics: Metrics,
  page: Snapshot,
  topOrigin: string,
  context: GatherContext,
  passwords: string[],
): Promise<Located> {
  let session: CdpTarget = { tabId: context.tab.tabId };
  let snapshot = page;
  let frameId: string | null = null;
  let node = await nodeUnder(session, point, { x: 0, y: 0 }, metrics, context);
  let found = underPoint(frame, snapshot, null, node, point);
  for (let steps = 0; found.box !== null && steps < frame.frames.length; steps++) {
    const into = found.box;
    const child = context.frames.list(context.tab.tabId).find((c) => c.sessionId === into.session);
    if (child === undefined) {
      break;
    }
    await checkOwnerInPlace(into, context);
    session = { tabId: context.tab.tabId, sessionId: child.sessionId };
    frameId = child.targetId;
    snapshot = await capture(session, context);
    node = await nodeUnder(session, point, into.content, await frameScroll(session, context), context);
    found = underPoint(frame, snapshot, child.sessionId, node, point);
  }
  const { at, owner, box } = found;
  if (at === null || owner !== null) {
    throw new Refusal(owner !== null && box === null && showsOwner(frame, owner) ? "NOT_ACTIONABLE" : "SCREENSHOT_OUTDATED");
  }
  return describe(snapshot, session, frameId, node, topOrigin, context, passwords);
}

async function nodeUnder(session: CdpTarget, point: PlacedPoint, origin: { x: number; y: number }, scroll: Metrics, context: GatherContext): Promise<number> {
  const hit = await sendCommand(
    session,
    "DOM.getNodeForLocation",
    {
      x: Math.floor(point.x - origin.x + scroll.pageX),
      y: Math.floor(point.y - origin.y + scroll.pageY),
      includeUserAgentShadowDOM: false,
      ignorePointerEventsNone: false,
    },
    context.timeoutMs(),
  );
  const node = numberField(hit, "backendNodeId");
  if (node === null) {
    throw new Refusal("NOT_ACTIONABLE");
  }
  return node;
}

function underPoint(frame: ScreenFrame, snapshot: Snapshot, session: string | null, node: number, point: PlacedPoint): UnderPoint {
  const at = findNode(snapshot, node);
  const owner = at !== null && ownsFrame(snapshot, at) ? { session, node } : null;
  return { at, owner, box: owner === null ? null : ownedFrame(frame, owner, point) };
}

async function checkOwnerInPlace(box: FrameBox, context: GatherContext): Promise<void> {
  const target: CdpTarget = box.owner.session === null ? { tabId: context.tab.tabId } : { tabId: context.tab.tabId, sessionId: box.owner.session };
  let model: unknown = null;
  try {
    model = await sendCommand(target, "DOM.getBoxModel", { backendNodeId: box.owner.node }, context.timeoutMs());
  } catch (error) {
    if (!(error instanceof CdpFailure) || cdpErrorCode(error) !== CDP_SERVER_ERROR) {
      throw error;
    }
  }
  if (!ownerInPlace(box, model)) {
    throw new Refusal("SCREENSHOT_OUTDATED");
  }
}

async function frameScroll(session: CdpTarget, context: GatherContext): Promise<Metrics> {
  const scroll = layoutMetrics(await sendCommand(session, "Page.getLayoutMetrics", {}, context.timeoutMs()));
  if (scroll === null) {
    throw new Refusal("NOT_ACTIONABLE");
  }
  return scroll;
}

async function onlyFocused(page: Snapshot, topOrigin: string, context: GatherContext, passwords: string[]): Promise<Located> {
  await context.frames.arm(context.tab.tabId, context.timeoutMs());
  const hit = soleFocus(await focusedNodes(context.tab.tabId, context.frames, context.timeoutMs));
  if (hit === null) {
    throw new Refusal("NOT_ACTIONABLE");
  }
  const snapshot = hit.frame === null ? page : await capture(hit.session, context);
  const at = findNode(snapshot, hit.node);
  const located = at === null || ownsFrame(snapshot, at) ? null : await describeFocused(snapshot, hit.session, hit.frame, hit.node, topOrigin, context, passwords);
  if (located === null) {
    throw new Refusal("NOT_ACTIONABLE");
  }
  return located;
}

function onScreenSite(located: Located | null, hit: PointHit | null, context: GatherContext): boolean {
  const sites = context.screen.sites;
  const own = located?.ownOrigin ?? null;
  const shown = hit === null || onSite(hit.point, sites);
  return own !== null && sites.includes(own) && shown;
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
  const basis = await basisDigest({ classification, topOrigin, frameOrigin: topOrigin, destinationOrigin: null, target: null, form: null, point: null });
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
    name: "",
    role: "",
    row: "",
    fields: [],
    point: null,
  };
}

async function capture(target: CdpTarget, context: GatherContext): Promise<Snapshot> {
  return asSnapshot(await sendCommand(target, "DOMSnapshot.captureSnapshot", SNAPSHOT_PARAMS, context.timeoutMs()));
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
  const { hits, droppedFrame } = await focusedNodes(context.tab.tabId, context.frames, context.timeoutMs);
  if (droppedFrame) {
    throw new Refusal("NOT_ACTIONABLE");
  }
  const hit = hits.find((h) => h.frame !== null) ?? hits[0];
  if (hit === undefined) {
    return null;
  }
  const snapshot = hit.frame === null ? page : await capture(hit.session, context);
  return describeFocused(snapshot, hit.session, hit.frame, hit.node, topOrigin, context, passwords);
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
  const formField = FIELD_TAGS.has(tag) || view.editable(i);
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
      hitArea: new Set([node, ...[...view.descendants(i), ...view.labelArea(i)].map((j) => ids[j] ?? -1)]),
      frameId: stringAt(strings, field(doc, "frameId")),
      frameTarget: frame,
      options: tag === "SELECT" ? facts.options(i) : [],
    },
    node: target,
    form: formIndex === null ? null : facts.form(formIndex, base, frameUrl),
    frameUrl,
    frameOrigin,
    ownOrigin: ownOrigin(snapshot, found.doc),
    linkUrl: href === null ? null : resolveHref(href, base),
    nearbyText: around === null ? "" : view.visibleText(around, MAX_NEARBY_TEXT),
    name: formField ? target.name : target.name || target.text,
  };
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
      actionUrl: resolveHref(this.view.attribute(index, "action") ?? "", base) ?? documentUrl,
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

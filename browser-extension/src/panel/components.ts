import { consentCopy, fileName, originParts, outcomeText, requestCopy, sizeText, stepReason } from "./view.ts";
import type { ConsentAnswer } from "../sw/protocol.ts";
import { charCount } from "../shared/chars.ts";
import { actionDescription, byAction, lengthText, type PerAction } from "../shared/descriptions.ts";
import type { ActionRequest, ActionView, HistoryEntry, PendingConsent, UserStepNote } from "../shared/types.ts";

type Tone = "primary" | "secondary";

interface Place {
  index: number;
  total: number;
}

interface ListItem {
  label: string;
  title: string;
  detail: string;
}

const STEP_FOLLOW_UP = " Do it in the tab, then tell the agent to continue.";

const DETAILS: PerAction<HTMLElement[]> = {
  click: (_args, view) => pageContext(view),
  type: (args) => framed(`Text to type, ${lengthText(charCount(args.text))}:`, args.text),
  select: (args) => [context([["Options", list(args.values.map((v) => ({ label: v, title: v, detail: "" })))]])],
  press_key: (_args, view) => pageContext(view),
  hover: () => [],
  wait: () => [],
  dialog_respond: (args) =>
    args.prompt_text === null ? [] : framed(`Text to enter, ${lengthText(charCount(args.prompt_text))}:`, args.prompt_text),
  upload: (args) => [
    context([["Files from the project", list(args.files.map((f) => ({ label: fileName(f.path), title: f.path, detail: sizeText(f.bytes) })))]]),
  ],
  navigate: (_args, view) => (view.address === null ? [] : framed("Address:", view.address)),
  close_tab: (_args, view) => [context([["Page", oneLine("dd", view.pageTitle)]])],
};

export function el<K extends keyof HTMLElementTagNameMap>(tag: K, text?: string, className?: string): HTMLElementTagNameMap[K] {
  const node = document.createElement(tag);
  if (text !== undefined) {
    node.textContent = text;
  }
  if (className !== undefined) {
    node.className = className;
  }
  return node;
}

export function button(label: string, enabled: boolean, tone: Tone, onClick: () => unknown): HTMLButtonElement {
  const node = el("button", label, tone);
  node.type = "button";
  node.disabled = !enabled;
  node.addEventListener("click", (event) => {
    if (event.isTrusted) {
      void onClick();
    }
  });
  return node;
}

export function oneLine(tag: "div" | "span" | "p" | "dd", text: string, className = ""): HTMLElement {
  const node = el(tag, text, `one-line ${className}`.trim());
  node.title = text;
  return node;
}

export function originLine(origin: string, className = "origin", withScheme = true): HTMLElement {
  const parts = originParts(origin);
  const node = el("span", undefined, className);
  if (withScheme) {
    node.append(el("span", parts.scheme, "scheme"));
  }
  node.append(el("span", parts.sub, "sub"), el("span", parts.domain, "domain"), parts.tail);
  return node;
}

export function waitingSection(first: HTMLElement, total: number): HTMLElement {
  const section = el("section", undefined, "attention");
  section.append(el("h2", "Waiting for your decision"), first);
  if (total > 1) {
    const more = total - 1;
    section.append(el("p", more === 1 ? "1 more request waits after this one." : `${more} more requests wait after this one.`, "queue-more small muted"));
  }
  return section;
}

export function actionCard(
  request: ActionRequest,
  projectLabel: string,
  place: Place,
  ready: boolean,
  onAnswer: (answer: ConsentAnswer) => unknown,
): HTMLElement {
  const { view } = request;
  const copy = requestCopy(view);
  const card = el("div", undefined, "card");
  card.append(requestHead(el("p", "Agent wants to:", "request-label"), place));
  const action = el("p", undefined, "request-action");
  action.append(el("span", copy.verb, "verb"));
  if (copy.name !== null) {
    const name = oneLine("span", `"${copy.name}"`);
    name.title = copy.name;
    action.append(name);
  }
  card.append(action, where(view.topOrigin, projectLabel));
  if (view.frameOrigin !== view.topOrigin) {
    card.append(alsoWhere("In a frame of: ", view.frameOrigin));
  }
  if (view.destinationOrigin !== null && view.destinationOrigin !== view.topOrigin) {
    card.append(alsoWhere("Goes to: ", view.destinationOrigin));
  }
  card.append(...details(view));
  const decision = el("div", undefined, "decision");
  decision.append(button("Allow once", ready, "primary", () => onAnswer("once")));
  if (request.taskAllowed) {
    decision.append(button("Allow on this site until the task ends", ready, "secondary", () => onAnswer("task")));
  }
  decision.append(button("Deny", true, "secondary", () => onAnswer("deny")));
  card.append(decision);
  return card;
}

export function siteCard(
  consent: PendingConsent,
  projectLabel: string,
  place: Place,
  ready: boolean,
  onDecide: (allow: boolean) => unknown,
): HTMLElement {
  const copy = consentCopy(consent, projectLabel);
  const host = originLine(consent.origin, "consent-host origin", false);
  const card = el("div", undefined, "card");
  card.append(requestHead(host, place), el("div", consent.origin, "muted origin"), el("p", copy.body));
  if (consent.address !== null) {
    card.append(...framed("Address:", consent.address));
  }
  const decision = el("div", undefined, "decision");
  decision.append(button(copy.allow, ready, "primary", () => onDecide(true)), button(copy.deny, true, "secondary", () => onDecide(false)));
  card.append(decision);
  return card;
}

export function stepCard(note: UserStepNote, tabTitle: string): HTMLElement {
  const card = el("div", undefined, "card");
  const text = el("p");
  text.append(...stepSentence(note));
  const site = el("p", "Site: ", "request-where");
  site.append(originLine(note.origin));
  const tab = oneLine("p", `Tab: ${tabTitle}`, "muted");
  tab.title = tabTitle;
  card.append(text, site, tab);
  return card;
}

export function stepNotice(note: UserStepNote): HTMLElement {
  const node = el("p", undefined, "step-note one-line");
  node.append(...stepSentence(note));
  node.title = node.textContent ?? "";
  return node;
}

export function nowLine(view: ActionView): HTMLElement {
  const text = actionDescription(view);
  const node = el("p", text, "now two-lines");
  node.title = text;
  return node;
}

export function historyLines(entries: readonly HistoryEntry[], waiting: boolean): HTMLElement[] {
  return waiting ? [] : entries.map(historyLine);
}

function stepSentence(note: UserStepNote): (HTMLElement | string)[] {
  return [el("strong", `This step is yours: ${stepReason(note.step)}.`), STEP_FOLLOW_UP];
}

function requestHead(first: HTMLElement, place: Place): HTMLElement {
  const head = el("div", undefined, "request-head");
  head.append(first);
  if (place.total > 1) {
    head.append(el("span", `${place.index} of ${place.total}`, "pill"));
  }
  return head;
}

function where(origin: string, projectLabel: string): HTMLElement {
  const node = el("p", "Site: ", "request-where");
  const project = el("span", projectLabel, "project");
  project.title = projectLabel;
  node.append(originLine(origin), " · Project: ", project);
  return node;
}

function alsoWhere(label: string, origin: string): HTMLElement {
  const node = el("p", label, "request-where");
  node.append(originLine(origin));
  return node;
}

function details(view: ActionView): HTMLElement[] {
  return byAction(DETAILS, view);
}

function pageContext(view: ActionView): HTMLElement[] {
  if (view.kind === "delete") {
    return [context([["Page", oneLine("dd", view.pageTitle)], ...(view.row === "" ? [] : [["Row", twoLines(view.row)] as const])])];
  }
  if (view.kind !== "submit") {
    return [];
  }
  const fields = view.fields.map((f) => ({ label: f.name === "" ? "Unnamed field" : f.name, title: f.name, detail: lengthText(f.length) }));
  return [context([["Page", oneLine("dd", view.pageTitle)], ...(fields.length === 0 ? [] : [["Fields", list(fields)] as const])])];
}

function framed(caption: string, text: string): HTMLElement[] {
  const body = el("pre", text, "typed-text");
  body.tabIndex = 0;
  return [el("p", caption, "typed-caption small muted"), body];
}

function context(rows: readonly (readonly [string, HTMLElement])[]): HTMLElement {
  const node = el("dl", undefined, "context");
  for (const [term, value] of rows) {
    node.append(el("dt", term), value);
  }
  return node;
}

function twoLines(text: string): HTMLElement {
  const node = el("dd", text, "two-lines");
  node.title = text;
  return node;
}

function list(items: ListItem[]): HTMLElement {
  const holder = el("dd");
  const ul = el("ul", undefined, "fields");
  for (const item of items) {
    const li = el("li");
    const label = el("span", item.label, "one-line grow");
    label.title = item.title;
    li.append(label);
    if (item.detail !== "") {
      li.append(el("span", item.detail, "length"));
    }
    ul.append(li);
  }
  holder.append(ul);
  return holder;
}

function historyLine(entry: HistoryEntry): HTMLElement {
  const what = entry.count > 1 ? `${entry.text} ×${entry.count}` : entry.text;
  const outcome = outcomeText(entry.outcome);
  const node = el("p", undefined, "history-entry small muted");
  node.append(oneLine("span", what, "grow"), el("span", outcome, "history-outcome"));
  node.title = `${what} · ${outcome}`;
  return node;
}

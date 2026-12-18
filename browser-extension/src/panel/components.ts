import {
  actionDescription,
  consentCopy,
  fileName,
  lengthText,
  originParts,
  requestCopy,
  sizeText,
  stepReason,
} from "./view.ts";
import type { ConsentAnswer } from "../sw/protocol.ts";
import type { ActionRequest, ActionView, PendingConsent, UserStepNote } from "../shared/types.ts";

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

export function originLine(origin: string): HTMLElement {
  const parts = originParts(origin);
  const node = el("span", undefined, "origin");
  node.append(el("span", parts.scheme, "scheme"), el("span", parts.sub, "sub"), el("span", parts.domain, "domain"), parts.port);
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
  const parts = originParts(consent.origin);
  const host = el("div", undefined, "consent-host origin");
  host.append(el("span", parts.sub, "sub"), el("span", parts.domain, "domain"), parts.port);
  const card = el("div", undefined, "card");
  card.append(requestHead(host, place), el("div", consent.origin, "muted origin"), el("p", copy.body));
  const decision = el("div", undefined, "decision");
  decision.append(button(copy.allow, ready, "primary", () => onDecide(true)), button(copy.deny, true, "secondary", () => onDecide(false)));
  card.append(decision);
  return card;
}

export function stepCard(note: UserStepNote, tabTitle: string): HTMLElement {
  const card = el("div", undefined, "card");
  const text = el("p");
  text.append(el("strong", `This step is yours: ${stepReason(note.step)}.`), " Do it in the tab, then tell the agent to continue.");
  const site = el("p", "Site: ", "request-where");
  site.append(originLine(note.origin));
  const tab = oneLine("p", `Tab: ${tabTitle}`, "muted");
  tab.title = tabTitle;
  card.append(text, site, tab);
  return card;
}

export function nowLine(view: ActionView): HTMLElement {
  const text = actionDescription(view);
  const node = el("p", text, "now two-lines");
  node.title = text;
  return node;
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
  const { action } = view;
  if ("type" in action) {
    return framed(`Text to type, ${lengthText([...action.type.text].length)}:`, action.type.text);
  }
  if ("dialog_respond" in action && action.dialog_respond.prompt_text !== null) {
    const text = action.dialog_respond.prompt_text;
    return framed(`Text to enter, ${lengthText([...text].length)}:`, text);
  }
  if ("navigate" in action && view.address !== null) {
    return framed("Address:", view.address);
  }
  if ("upload" in action) {
    return [
      context([
        ["Files from the project", list(action.upload.files.map((f) => ({ label: fileName(f.path), title: f.path, detail: sizeText(f.bytes) })))],
      ]),
    ];
  }
  if ("select" in action) {
    return [context([["Options", list(action.select.values.map((v) => ({ label: v, title: v, detail: "" })))]])];
  }
  if (view.kind === "delete") {
    return [context([["Page", oneLine("dd", view.pageTitle)], ...(view.row === "" ? [] : [["Row", twoLines(view.row)] as const])])];
  }
  if (view.kind === "submit" || "close_tab" in action) {
    const fields = view.fields.map((f) => ({ label: f.name === "" ? "Unnamed field" : f.name, title: f.name, detail: lengthText(f.length) }));
    return [context([["Page", oneLine("dd", view.pageTitle)], ...(fields.length === 0 ? [] : [["Fields", list(fields)] as const])])];
  }
  return [];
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

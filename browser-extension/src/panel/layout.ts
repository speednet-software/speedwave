import { button, el, iconButton, oneLine, originLine } from "./components.ts";
import { icon } from "./icons.ts";
import { dockLabel, errorText, originParts, stateLabel, type AgentState } from "./view.ts";
import type { SessionTab } from "../shared/types.ts";

export interface Message {
  text: string;
  error: boolean;
}

interface DockView {
  state: AgentState;
  tabs: number;
  confirming: boolean;
  message: Message | null;
}

interface DockActions {
  pause(): unknown;
  resume(): unknown;
  askEnd(): unknown;
  cancelEnd(): unknown;
  end(): unknown;
}

interface TabActions {
  remove(tabId: number): unknown;
  add(): unknown;
}

interface NoSessionView {
  project: string | null;
  waiting: boolean;
  refusal: string | null;
}

const STATE_ICON: Record<AgentState, "pause" | "clock" | "hand" | "dot"> = {
  paused: "pause",
  waiting: "clock",
  step: "hand",
  working: "dot",
  idle: "dot",
};

export function topBar(connection: string, connected: boolean, project: string | null): HTMLElement {
  const node = el("header", undefined, "top");
  const conn = el("span", undefined, "conn");
  conn.append(el("span", undefined, connected ? "dot green" : "dot"), connection);
  node.append(icon("logo", "logo"), el("span", "Speedwave", "brand"), conn);
  if (project !== null) {
    const chip = el("span", project, "project");
    chip.title = `Active project in Speedwave Desktop: ${project}`;
    node.append(chip);
  }
  return node;
}

export function statusStrip(state: AgentState, pills: readonly string[], marked: string | null): HTMLElement {
  const node = el("div", undefined, "strip");
  const label = el("span", undefined, `state ${state}`);
  label.append(icon(STATE_ICON[state]), stateLabel(state));
  node.append(label, ...pills.map((p) => el("span", p, "pill")));
  if (marked !== null) {
    node.append(el("span", marked, "pill amber"));
  }
  return node;
}

export function dock(view: DockView, actions: DockActions): HTMLElement {
  const node = el("footer", undefined, "dock");
  node.setAttribute("aria-label", "Session controls");
  if (view.confirming) {
    node.append(endConfirmation(actions));
    return node;
  }
  if (view.message !== null) {
    const toast = el("p", view.message.text, view.message.error ? "toast error" : "toast");
    toast.setAttribute("role", "status");
    node.append(toast);
  }
  const { label, sub } = dockLabel(view.state, view.tabs);
  const text = el("div", undefined, "dock-label");
  text.append(el("b", label), el("span", sub, "dock-sub"));
  const main =
    view.state === "paused"
      ? button("Resume", true, "primary", actions.resume, "play")
      : button("Pause", true, "secondary", actions.pause, "pause");
  if (view.state !== "paused") {
    main.title = "Pauses the agent in all session tabs. Nothing runs until you resume.";
  }
  const row = el("div", undefined, "dock-row");
  row.append(text, main, button("End session", true, "secondary", actions.askEnd));
  node.append(row);
  return node;
}

export function tabsSection(tabs: readonly SessionTab[], projectLabel: string, ready: boolean, actions: TabActions): HTMLElement {
  const section = el("section", undefined, "sect");
  const heading = el("h2");
  heading.append(el("span", "Agent's tabs"), el("span", String(tabs.length), "count"));
  const list = el("ul", undefined, "tabs");
  if (tabs.length === 0) {
    list.append(el("li", `Add tabs to the Speedwave: ${projectLabel} session.`, "tabs-empty muted"));
  }
  for (const tab of tabs) {
    list.append(tabRow(tab, actions));
  }
  const add = button("Add this tab", ready, "secondary", actions.add, "plus");
  add.classList.add("add-tab");
  section.append(heading, list, add);
  return section;
}

export function pairingSteps(error: string | null, onPair: () => unknown): HTMLElement {
  const node = el("div", undefined, "empty");
  const steps = el("ol", undefined, "steps");
  steps.append(
    el("li", "In Speedwave Desktop open Browser, and choose Pair a browser."),
    el("li", "Click Pair with Speedwave Desktop below."),
    el("li", "Type the code this panel shows into Speedwave Desktop."),
  );
  node.append(
    el("h3", "Connect this browser to Speedwave"),
    el("p", "The agent in Speedwave Desktop can then read, and if you allow it, work in the tabs you add."),
    steps,
  );
  if (error !== null) {
    node.append(el("p", errorText(error), "error"));
  }
  node.append(actionRow(button("Pair with Speedwave Desktop", true, "primary", onPair)));
  return node;
}

export function pairingCode(view: { code: string; remainingMs: number | null }, onCancel: () => unknown): HTMLElement {
  const node = el("div", undefined, "empty");
  const digits = el("div", `${view.code.slice(0, 3)} ${view.code.slice(3)}`, "code");
  digits.setAttribute("aria-label", `Pairing code ${[...view.code].join(" ")}`);
  node.append(el("h3", "Type this code in Speedwave Desktop"), digits);
  if (view.remainingMs !== null) {
    node.append(el("div", expiryText(view.remainingMs), "expiry"));
  }
  node.append(
    el("p", "Check that Speedwave Desktop shows the pairing request for this browser before you type the code."),
    actionRow(button("Cancel pairing", true, "secondary", onCancel)),
  );
  return node;
}

export function expiryText(remainingMs: number): string {
  if (remainingMs <= 0) {
    return "expired";
  }
  const seconds = Math.ceil(remainingMs / 1000);
  return `expires in ${Math.floor(seconds / 60)}:${String(seconds % 60).padStart(2, "0")}`;
}

export function connectionProblem(title: string, text: string, error: string | null, retry: HTMLElement | null): HTMLElement {
  const node = el("div", undefined, "empty");
  node.append(el("h3", title), el("p", text));
  if (error !== null) {
    node.append(el("p", errorText(error), "error"));
  }
  if (retry !== null) {
    node.append(actionRow(retry));
  }
  return node;
}

export function noSession(view: NoSessionView, onAdd: () => unknown): HTMLElement {
  const node = el("div", undefined, "empty");
  const label = view.project === null ? "Add this tab" : `Add this tab to ${view.project}`;
  if (view.waiting) {
    node.append(el("h3", "Waiting for Speedwave Desktop to open a session"));
  } else {
    const intro = el("p");
    if (view.project === null) {
      intro.append("Adding a tab asks Speedwave Desktop to open a session for the active project.");
    } else {
      intro.append("Add a tab to give the agent of ", el("b", view.project, "mono"), " access to it. Speedwave Desktop opens a session and puts the tab in the Speedwave tab group.");
    }
    node.append(el("h3", "No session"), intro);
  }
  node.append(actionRow(button(label, view.refusal === null && !view.waiting, "primary", onAdd, "plus")));
  if (view.refusal !== null) {
    node.append(el("p", view.refusal, "small muted"));
  }
  node.append(el("p", "The agent sees only the tabs you add. You can remove a tab or end the session at any time.", "small muted"));
  return node;
}

function endConfirmation(actions: DockActions): HTMLElement {
  const box = el("div", undefined, "confirm-end");
  box.setAttribute("role", "alertdialog");
  box.setAttribute("aria-labelledby", "end-question");
  const question = el("p");
  question.id = "end-question";
  question.append(el("b", "End the session?"), " The agent loses access to these tabs. The tabs stay open and leave the Speedwave group.");
  const cancel = button("Cancel", true, "secondary", actions.cancelEnd);
  cancel.classList.add("end-cancel");
  const row = el("div", undefined, "confirm-row");
  row.append(button("End session", true, "danger", actions.end, "stop"), cancel);
  box.append(question, row);
  return box;
}

function tabRow(tab: SessionTab, actions: TabActions): HTMLElement {
  const name = tab.title === "" ? tab.origin : tab.title;
  const item = el("li");
  const text = el("div", undefined, "txt");
  text.append(oneLine("span", name, "title"), originLine(tab.origin, "origin host", false));
  if (tab.paused) {
    text.append(el("span", "Paused by another extension", "warn"));
  }
  const remove = iconButton("x", `Remove ${name} from the session`, true, () => actions.remove(tab.tabId));
  remove.title = "Remove from the session";
  item.append(el("span", originParts(tab.origin).domain.slice(0, 1), "fav"), text, remove);
  return item;
}

function actionRow(node: HTMLElement): HTMLElement {
  const row = el("div", undefined, "actions");
  row.append(node);
  return row;
}

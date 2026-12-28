import { activity, type NowRow } from "./activity.ts";
import { actionCard, button, el, offerCard, siteCard, stepCard, waitingSection } from "./components.ts";
import { connectionProblem, dock, expiryText, noSession, pairingCode, pairingSteps, statusStrip, tabsSection, topBar, type Message } from "./layout.ts";
import { agentState, answerFlash, connectionLabel, errorText, FLASH_MS, linkText, screenshotPill, sessionPills, siteFlash, stopText } from "./view.ts";
import { paintCrop } from "./crop.ts";
import { icon } from "./icons.ts";
import { actionDescription } from "../shared/descriptions.ts";
import { SESSION_KEYS, type ActionView, type ActState, type LinkStatus, type PanelRequest, type PanelResponse, type SessionState } from "../shared/types.ts";

const root = document.getElementById("app");
const built = new WeakMap<HTMLElement, string>();
const top = el("div");
const strip = el("div");
const body = el("div", undefined, "body");
const empty = el("div");
const alerts = el("div", undefined, "stack");
const tabs = el("div");
const foot = el("p", "Level, consent and the site list are set in Speedwave Desktop, Browser.", "foot-note");
const footer = el("div");
const steps = activity((run, ms) => setTimeout(run, ms));
let message: Message | null = null;
let flashTimer: ReturnType<typeof setTimeout> | null = null;
let confirmingEnd = false;
let codeExpiresAt: number | null = null;
const EXPIRY_TICK_MS = 1000;

body.append(empty, alerts, steps.node, tabs, foot);
const panel = el("div", undefined, "panel");
panel.append(top, strip, body, footer);
root?.replaceChildren(panel);

async function request(req: PanelRequest): Promise<PanelResponse> {
  const response = (await chrome.runtime.sendMessage(req)) as PanelResponse | undefined;
  return response ?? { ok: false, error: "No answer from the extension" };
}

async function run(req: PanelRequest, success: string): Promise<void> {
  const response = await request(req);
  show(response.ok ? { text: success, error: false } : { text: response.error, error: true });
}

async function quietly(req: PanelRequest): Promise<void> {
  const response = await request(req);
  if (!response.ok) {
    show({ text: response.error, error: true });
  }
}

function show(next: Message): void {
  message = next;
  if (flashTimer !== null) {
    clearTimeout(flashTimer);
    flashTimer = null;
  }
  if (!next.error) {
    flashTimer = setTimeout(() => {
      message = null;
      flashTimer = null;
      void render();
    }, FLASH_MS);
  }
  void render();
}

async function addTab(tabId: number, projectLabel?: string): Promise<void> {
  const req: PanelRequest = projectLabel === undefined ? { cmd: "add_tab", tabId } : { cmd: "add_tab", tabId, projectLabel };
  await run(req, "Tab sent to Speedwave.");
}

async function addThisTab(projectLabel?: string): Promise<void> {
  const [tab] = await chrome.tabs.query({ active: true, currentWindow: true });
  if (tab?.id === undefined) {
    show({ text: "No active tab in this window.", error: true });
    return;
  }
  await addTab(tab.id, projectLabel);
}

async function render(): Promise<void> {
  const items = await chrome.storage.session.get([
    SESSION_KEYS.link,
    SESSION_KEYS.session,
    SESSION_KEYS.pendingTabs,
    SESSION_KEYS.activeProject,
    SESSION_KEYS.act,
  ]);
  const link = (items[SESSION_KEYS.link] as LinkStatus | undefined) ?? { state: "disconnected", code: null, expiresAt: null, error: null };
  const session = (items[SESSION_KEYS.session] as SessionState | undefined) ?? null;
  const waiting = session === null && items[SESSION_KEYS.pendingTabs] !== undefined;
  const active = items[SESSION_KEYS.activeProject] as string | null | undefined;
  const act = (items[SESSION_KEYS.act] as ActState | undefined) ?? { requests: [], steps: [], now: null, history: [], offers: [] };
  const ready = link.state === "ready";
  codeExpiresAt = link.state === "code" ? link.expiresAt : null;
  const project = session?.projectLabel ?? (typeof active === "string" ? active : null);

  fill(top, [link.state, project], () => [topBar(connectionLabel(link.state), ready, project)]);
  const inSession = session !== null;
  for (const node of [strip, alerts, steps.node, tabs, foot, footer]) {
    node.hidden = !inSession;
  }
  empty.hidden = inSession;
  if (session === null) {
    confirmingEnd = false;
    fill(empty, [link, active ?? null, waiting, message], () => [noSessionBody(link, active, waiting)]);
    return;
  }
  const requests = act.requests.filter((r) => r.session === session.id);
  const ownSteps = act.steps.filter((s) => s.session === session.id && session.tabs.some((t) => t.ref === s.tab));
  const asking = requests.length > 0 || session.consents.length > 0;
  const running = act.now?.session === session.id ? act.now.view : null;
  const state = agentState({ halted: session.halted, asking, step: ownSteps.length > 0, running: running !== null });
  const marked = screenshotPill(session);
  fill(strip, [state, session.level, session.consent, session.sites.mode, marked], () => [statusStrip(state, sessionPills(session), marked)]);
  const offers = act.offers.filter((o) => o.session === session.id);
  fill(alerts, [session, requests, ownSteps, offers, ready, link.error], () => alertSections(session, act, ready, link.error));
  steps.show({ entries: act.history.filter((h) => h.session === session.id), now: nowRow(running, requests[0]?.view ?? null) });
  fill(tabs, [session.tabs, session.offered, session.halted, session.projectLabel, ready], () => tabSections(session, ready));
  const opened = fill(footer, [state, session.tabs.length, confirmingEnd, message], () => [
    dock(
      { state, tabs: session.tabs.length, confirming: confirmingEnd, message },
      {
        pause: () => run({ cmd: "stop" }, "Paused."),
        resume: () => run({ cmd: "resume" }, "Resumed."),
        askEnd: () => setConfirming(true),
        cancelEnd: () => setConfirming(false),
        end: endSession,
      },
    ),
  ]);
  if (opened && confirmingEnd) {
    footer.querySelector<HTMLButtonElement>(".end-cancel")?.focus();
  }
}

function fill(slot: HTMLElement, inputs: unknown, build: () => (HTMLElement | string)[]): boolean {
  const key = JSON.stringify(inputs);
  if (built.get(slot) === key) {
    return false;
  }
  built.set(slot, key);
  slot.replaceChildren(...build());
  return true;
}

function noSessionBody(link: LinkStatus, active: string | null | undefined, waiting: boolean): HTMLElement {
  const holder = el("div");
  if (link.state === "unpaired") {
    holder.append(pairingSteps(link.error, () => run({ cmd: "pair" }, "Pairing started.")));
  } else if (link.state === "code" && link.code !== null) {
    const remainingMs = link.expiresAt === null ? null : link.expiresAt - Date.now();
    holder.append(pairingCode({ code: link.code, remainingMs }, () => run({ cmd: "cancel_pairing" }, "Pairing cancelled.")));
  } else if (link.state !== "ready") {
    holder.append(connectionProblem(connectionLabel(link.state), linkText(link.state), link.error, retryButton(link)));
  } else {
    if (link.error !== null) {
      holder.append(el("p", errorText(link.error), "error"));
    }
    const project = typeof active === "string" ? active : null;
    holder.append(noSession({ project, waiting, refusal: addRefusal(link, active) }, () => addThisTab(active ?? undefined)));
  }
  if (message !== null) {
    holder.append(el("p", message.text, message.error ? "error" : "flash"));
  }
  return holder;
}

function retryButton(link: LinkStatus): HTMLElement | null {
  if (link.state === "code" || link.state === "pairing" || link.state === "connecting" || link.state === "authenticating") {
    return null;
  }
  const label = link.state === "host_missing" ? "Check again" : "Connect again";
  return button(label, true, "secondary", () => run({ cmd: "connect" }, "Connecting."));
}

function addRefusal(link: LinkStatus, active: string | null | undefined): string | null {
  if (link.state !== "ready") {
    return "Connect to Speedwave Desktop to add tabs.";
  }
  if (active === undefined) {
    return "Waiting for Speedwave Desktop to name the active project.";
  }
  return active === null ? "No project in Speedwave Desktop has the browser integration on." : null;
}

function alertSections(session: SessionState, act: ActState, ready: boolean, error: string | null): HTMLElement[] {
  const sections: HTMLElement[] = [];
  if (error !== null) {
    sections.push(el("p", errorText(error), "error"));
  }
  if (session.halted) {
    const banner = el("div", undefined, "banner");
    banner.append(icon("pause"), el("div", stopText(session.stoppedBy, session.level)));
    sections.push(banner);
  }
  const requests = act.requests.filter((r) => r.session === session.id);
  const total = requests.length + session.consents.length;
  const place = { index: 1, total };
  const [request] = requests;
  const [site] = session.consents;
  if (request !== undefined) {
    const card = actionCard(
      request,
      session.projectLabel,
      place,
      ready,
      (answer) => run({ cmd: "answer", consentId: request.consentId, digest: request.digest, answer }, answerFlash(answer)),
      paintCrop,
    );
    sections.push(waitingSection(card, total));
  } else if (site !== undefined) {
    const card = siteCard(site, session.projectLabel, place, ready, (allow) =>
      run({ cmd: "consent", origin: site.origin, address: site.address, allow }, siteFlash(allow)),
    );
    sections.push(waitingSection(card, total));
  }
  const userSteps = act.steps.filter((s) => s.session === session.id);
  if (userSteps.length > 0) {
    const section = el("section", undefined, "sect attention");
    section.append(el("h2", "Your step"));
    for (const step of userSteps) {
      const tab = session.tabs.find((t) => t.ref === step.tab);
      if (tab !== undefined) {
        section.append(stepCard(step, tab.title === "" ? tab.origin : tab.title));
      }
    }
    sections.push(section);
  }
  for (const offer of act.offers.filter((o) => o.session === session.id)) {
    const section = el("section", undefined, "attention");
    section.append(
      offerCard(offer, ready, (setUp) =>
        setUp
          ? run({ cmd: "screenshots", origin: offer.origin, setUp }, "Sent to Speedwave Desktop.")
          : quietly({ cmd: "screenshots", origin: offer.origin, setUp }),
      ),
    );
    sections.push(section);
  }
  if (session.downloadBlocked) {
    sections.push(el("p", "A download started while the agent was working was cancelled. If you started it, start it again.", "error"));
  }
  for (const origin of session.sitesNotAdded) {
    sections.push(
      el(
        "p",
        `Speedwave Desktop did not add ${new URL(origin).host} to the project's sites. The list may be full; remove a site in Speedwave Desktop.`,
        "error",
      ),
    );
  }
  return sections;
}

function nowRow(running: ActionView | null, waiting: ActionView | null): NowRow | null {
  if (running !== null) {
    return { text: actionDescription(running), origin: running.topOrigin, waiting: false };
  }
  return waiting === null ? null : { text: actionDescription(waiting), origin: waiting.topOrigin, waiting: true };
}

function tabSections(session: SessionState, ready: boolean): HTMLElement[] {
  const sections = [
    tabsSection(session.tabs, session.projectLabel, ready && !session.halted, {
      remove: (tabId) => run({ cmd: "remove_tab", tabId }, "Tab removed from the session."),
      add: () => addThisTab(),
    }),
  ];
  if (session.offered.length > 0) {
    const offered = el("section", undefined, "sect");
    offered.append(
      el("h2", "Offered tabs"),
      el("p", "Tabs opened from the session or moved to another site. The agent cannot read them until you add them.", "small muted"),
    );
    const list = el("ul", undefined, "tabs");
    for (const tab of session.offered) {
      const item = el("li");
      item.append(
        el("span", tab.origin ?? "Opened from a session tab", "txt tab-title"),
        button("Add", ready && !session.halted, "secondary", () => addTab(tab.tabId)),
      );
      list.append(item);
    }
    offered.append(list);
    sections.push(offered);
  }
  return sections;
}

function setConfirming(next: boolean): void {
  confirmingEnd = next;
  void render();
}

async function endSession(): Promise<void> {
  confirmingEnd = false;
  await run({ cmd: "end" }, "Session ended.");
}

setInterval(() => {
  const expiry = empty.querySelector<HTMLElement>(".expiry");
  if (expiry !== null && codeExpiresAt !== null) {
    expiry.textContent = expiryText(codeExpiresAt - Date.now());
  }
}, EXPIRY_TICK_MS);

chrome.storage.session.onChanged.addListener(() => {
  void render();
});

void render();
void request({ cmd: "open" });

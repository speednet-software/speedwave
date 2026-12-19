import { actionCard, button, el, historyLines, nowLine, oneLine, originLine, siteCard, stepCard, stepNotice, waitingSection } from "./components.ts";
import { answerFlash, errorText, FLASH_MS, linkText, sessionSummary, siteFlash, stopText } from "./view.ts";
import { SESSION_KEYS, type ActState, type LinkStatus, type PanelRequest, type PanelResponse, type SessionState } from "../shared/types.ts";

const root = document.getElementById("app");
let message: { text: string; error: boolean } | null = null;
let flashTimer: ReturnType<typeof setTimeout> | null = null;

async function request(req: PanelRequest): Promise<PanelResponse> {
  const response = (await chrome.runtime.sendMessage(req)) as PanelResponse | undefined;
  return response ?? { ok: false, error: "No answer from the extension" };
}

async function run(req: PanelRequest, success: string): Promise<void> {
  const response = await request(req);
  show(response.ok ? { text: success, error: false } : { text: response.error, error: true });
}

function show(next: { text: string; error: boolean }): void {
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

function formatCode(code: string): string {
  return `${code.slice(0, 3)} ${code.slice(3)}`;
}

async function render(): Promise<void> {
  if (root === null) {
    return;
  }
  const items = await chrome.storage.session.get([
    SESSION_KEYS.link,
    SESSION_KEYS.session,
    SESSION_KEYS.pendingTabs,
    SESSION_KEYS.activeProject,
    SESSION_KEYS.act,
  ]);
  const link = (items[SESSION_KEYS.link] as LinkStatus | undefined) ?? { state: "disconnected", code: null, error: null };
  const session = (items[SESSION_KEYS.session] as SessionState | undefined) ?? null;
  const waiting = session === null && items[SESSION_KEYS.pendingTabs] !== undefined;
  const active = items[SESSION_KEYS.activeProject] as string | null | undefined;
  const act = (items[SESSION_KEYS.act] as ActState | undefined) ?? { requests: [], steps: [], now: null, history: [] };
  const ready = link.state === "ready";

  const body = el("div", undefined, "panel-body");
  body.append(header(link, session));
  if (!ready) {
    body.append(connection(link));
  } else if (link.error !== null) {
    body.append(el("p", errorText(link.error), "error"));
  }
  const dock = el("div", undefined, "dock");
  if (session === null) {
    body.append(noSession(link, active, waiting));
  } else {
    body.append(...actSections(session, act, ready), ...sessionSections(session, ready));
    const [step] = act.steps.filter((s) => s.session === session.id && session.tabs.some((t) => t.ref === s.tab));
    if (step !== undefined) {
      dock.append(stepNotice(step));
    }
    if (act.now?.session === session.id) {
      dock.append(nowLine(act.now.view));
    }
    const asking = session.consents.length > 0 || act.requests.some((r) => r.session === session.id);
    dock.append(...historyLines(act.history.filter((h) => h.session === session.id), asking));
    dock.append(sessionControls(session));
  }
  if (message !== null) {
    body.append(el("p", message.text, message.error ? "error" : "flash"));
  }
  const panel = el("div", undefined, "panel");
  panel.append(body);
  if (session !== null) {
    panel.append(dock);
  }
  root.replaceChildren(panel);
}

function header(link: LinkStatus, session: SessionState | null): HTMLElement {
  const node = el("header");
  const title = el("div", undefined, "title");
  title.append(el("h1", "Speedwave"));
  if (link.state === "ready") {
    title.append(el("span", linkText(link.state), "pill"));
  }
  node.append(title);
  if (session !== null) {
    node.append(oneLine("p", sessionSummary(session), "muted"));
  }
  return node;
}

function connection(link: LinkStatus): HTMLElement {
  const section = el("section");
  section.append(el("h2", "Connection"), el("p", linkText(link.state)));
  if (link.state === "code" && link.code !== null) {
    section.append(el("p", formatCode(link.code), "code"));
    section.append(el("p", "Check that Speedwave Desktop shows the pairing request, then type the code there.", "muted"));
  }
  if (link.error !== null) {
    section.append(el("p", errorText(link.error), "error"));
  }
  if (link.state === "unpaired") {
    section.append(button("Pair with Speedwave Desktop", true, "primary", () => run({ cmd: "pair" }, "Pairing started.")));
  } else if (link.state !== "code" && link.state !== "pairing") {
    const label = link.state === "host_missing" ? "Check again" : "Connect again";
    section.append(button(label, true, "secondary", () => run({ cmd: "connect" }, "Connecting.")));
  }
  return section;
}

function actSections(session: SessionState, act: ActState, ready: boolean): HTMLElement[] {
  const sections: HTMLElement[] = [];
  const requests = act.requests.filter((r) => r.session === session.id);
  const total = requests.length + session.consents.length;
  const place = { index: 1, total };
  const [request] = requests;
  const [site] = session.consents;
  if (request !== undefined) {
    const card = actionCard(request, session.projectLabel, place, ready, (answer) =>
      run({ cmd: "answer", consentId: request.consentId, digest: request.digest, answer }, answerFlash(answer)),
    );
    sections.push(waitingSection(card, total));
  } else if (site !== undefined) {
    const card = siteCard(site, session.projectLabel, place, ready, (allow) =>
      run({ cmd: "consent", origin: site.origin, address: site.address, allow }, siteFlash(allow)),
    );
    sections.push(waitingSection(card, total));
  }
  const steps = act.steps.filter((s) => s.session === session.id);
  if (steps.length > 0) {
    const section = el("section", undefined, "attention");
    section.append(el("h2", "Your step"));
    for (const step of steps) {
      const tab = session.tabs.find((t) => t.ref === step.tab);
      if (tab !== undefined) {
        section.append(stepCard(step, tab.title === "" ? tab.origin : tab.title));
      }
    }
    sections.push(section);
  }
  return sections;
}

function noSession(link: LinkStatus, active: string | null | undefined, waiting: boolean): HTMLElement {
  const section = el("section");
  section.append(el("h2", "Session"));
  if (waiting) {
    section.append(el("p", "Waiting for Speedwave Desktop to open a session.", "muted"));
  } else {
    section.append(el("p", "No session. Adding a tab asks Speedwave Desktop to open one for the active project.", "muted"));
  }
  const refusal = addRefusal(link, active);
  const label = typeof active === "string" ? `Add this tab to ${active}` : "Add this tab";
  section.append(button(label, refusal === null && !waiting, "primary", () => addThisTab(active ?? undefined)));
  if (refusal !== null) {
    section.append(el("p", refusal, "muted"));
  }
  return section;
}

function sessionSections(session: SessionState, ready: boolean): HTMLElement[] {
  const sections: HTMLElement[] = [];
  if (session.halted) {
    sections.push(el("p", stopText(session.stoppedBy, session.level), "error"));
  }

  const tabs = el("section");
  tabs.append(el("h2", `Agent's tabs (${session.tabs.length})`));
  const list = el("ul");
  if (session.tabs.length === 0) {
    list.append(el("li", `Add tabs to the Speedwave: ${session.projectLabel} session.`, "muted"));
  }
  for (const tab of session.tabs) {
    const item = el("li", undefined, "row");
    const text = el("div", undefined, "grow");
    const where = el("div", undefined, "muted");
    where.append(originLine(tab.origin));
    text.append(oneLine("div", tab.title === "" ? tab.origin : tab.title), where);
    if (tab.paused) {
      text.append(el("div", "Paused by another extension", "error"));
    }
    item.append(text, button("Remove", true, "secondary", () => run({ cmd: "remove_tab", tabId: tab.tabId }, "Tab removed from the session.")));
    list.append(item);
  }
  tabs.append(list, button("Add this tab", ready && !session.halted, "primary", () => addThisTab()));
  sections.push(tabs);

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

  if (session.offered.length > 0) {
    const offered = el("section");
    offered.append(
      el("h2", "Offered tabs"),
      el("p", "Tabs opened from the session or moved to another site. The agent cannot read them until you add them.", "muted"),
    );
    const list = el("ul");
    for (const tab of session.offered) {
      const item = el("li", undefined, "row");
      item.append(
        el("div", tab.origin ?? "Opened from a session tab", "tab-title grow"),
        button("Add", ready && !session.halted, "secondary", () => addTab(tab.tabId)),
      );
      list.append(item);
    }
    offered.append(list);
    sections.push(offered);
  }

  sections.push(el("p", "Change what the agent can do and the site list in Speedwave Desktop.", "muted small"));
  return sections;
}

function sessionControls(session: SessionState): HTMLElement {
  const controls = el("div", undefined, "controls");
  controls.append(
    session.halted
      ? button("Resume agent", true, "primary", () => run({ cmd: "resume" }, "Resumed."))
      : button("Pause agent", true, "secondary", () => run({ cmd: "stop" }, "Paused.")),
    button("End session", true, "secondary", () => run({ cmd: "end" }, "Session ended.")),
  );
  return controls;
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

chrome.storage.session.onChanged.addListener(() => {
  void render();
});

void render();
void request({ cmd: "open" });

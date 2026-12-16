import {
  SESSION_KEYS,
  type LinkStatus,
  type PanelRequest,
  type PanelResponse,
  type PendingConsent,
  type SessionState,
} from "../shared/types.ts";
import { consentCopy, errorText, FLASH_MS, linkText, sessionSummary, stopText } from "./view.ts";

type Tone = "primary" | "secondary";

const root = document.getElementById("app");
let message: { text: string; error: boolean } | null = null;
let flashTimer: ReturnType<typeof setTimeout> | null = null;

function el<K extends keyof HTMLElementTagNameMap>(tag: K, text?: string, className?: string): HTMLElementTagNameMap[K] {
  const node = document.createElement(tag);
  if (text !== undefined) {
    node.textContent = text;
  }
  if (className !== undefined) {
    node.className = className;
  }
  return node;
}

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

function button(label: string, enabled: boolean, tone: Tone, onClick: () => Promise<void>): HTMLButtonElement {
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
  ]);
  const link = (items[SESSION_KEYS.link] as LinkStatus | undefined) ?? { state: "disconnected", code: null, error: null };
  const session = (items[SESSION_KEYS.session] as SessionState | undefined) ?? null;
  const waiting = session === null && items[SESSION_KEYS.pendingTabs] !== undefined;
  const active = items[SESSION_KEYS.activeProject] as string | null | undefined;
  const ready = link.state === "ready";

  const children: HTMLElement[] = [header(link, session)];
  if (!ready) {
    children.push(connection(link));
  } else if (link.error !== null) {
    children.push(el("p", errorText(link.error), "error"));
  }
  if (session !== null && session.consents.length > 0) {
    children.push(consents(session, ready));
  }
  if (session === null) {
    children.push(noSession(link, active, waiting));
  } else {
    children.push(...sessionSections(session, ready));
  }
  if (message !== null) {
    children.push(el("p", message.text, message.error ? "error" : "flash"));
  }
  root.replaceChildren(...children);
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
    node.append(el("p", sessionSummary(session), "muted"));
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

function consents(session: SessionState, ready: boolean): HTMLElement {
  const section = el("section", undefined, "attention");
  section.append(el("h2", "Waiting for your decision"));
  for (const consent of session.consents) {
    section.append(consentCard(consent, session.projectLabel, ready));
  }
  return section;
}

function consentCard(consent: PendingConsent, projectLabel: string, ready: boolean): HTMLElement {
  const copy = consentCopy(consent, projectLabel);
  const card = el("div", undefined, "card");
  card.append(el("div", copy.host, "consent-host"), el("div", consent.origin, "muted"), el("p", copy.body));
  const controls = el("div", undefined, "controls");
  controls.append(
    button(copy.allow, ready, "primary", () => run({ cmd: "consent", origin: consent.origin, allow: true }, `${copy.host} allowed.`)),
    button(copy.deny, true, "secondary", () =>
      run({ cmd: "consent", origin: consent.origin, allow: false }, `${copy.host} denied for this session.`),
    ),
  );
  card.append(controls);
  return card;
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
    sections.push(el("p", stopText(session.stoppedBy), "error"));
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
    text.append(el("div", tab.title === "" ? tab.origin : tab.title, "tab-title"), el("div", tab.origin, "muted"));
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

  const controls = el("div", undefined, "controls footer");
  controls.append(
    session.halted
      ? button("Resume agent", true, "primary", () => run({ cmd: "resume" }, "Resumed."))
      : button("Pause agent", true, "secondary", () => run({ cmd: "stop" }, "Paused.")),
    button("End session", true, "secondary", () => run({ cmd: "end" }, "Session ended.")),
  );
  sections.push(controls, el("p", "Change what the agent can do and the site list in Speedwave Desktop.", "muted small"));
  return sections;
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

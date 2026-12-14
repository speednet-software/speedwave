import {
  SESSION_KEYS,
  type LinkState,
  type LinkStatus,
  type PanelRequest,
  type PanelResponse,
  type PendingConsent,
  type SessionState,
} from "../shared/types.ts";

const STATE_TEXT: Record<LinkState, string> = {
  disconnected: "Not connected to Speedwave Desktop.",
  connecting: "Connecting to Speedwave Desktop...",
  host_missing: "Speedwave Desktop is not installed for this browser. Turn on the browser integration in Speedwave Desktop.",
  host_forbidden: "Speedwave Desktop does not accept this build of the extension.",
  desktop_unavailable: "Speedwave Desktop is not running.",
  unpaired: "This browser is not paired with Speedwave Desktop yet.",
  pairing: "Pairing...",
  code: "Type this code in Speedwave Desktop:",
  authenticating: "Checking the pairing...",
  ready: "Connected to Speedwave Desktop.",
  update_extension: "Update the Speedwave extension to work with this Speedwave Desktop.",
  update_desktop: "Update Speedwave Desktop to work with this extension.",
  failed: "The connection to Speedwave Desktop failed.",
};

const root = document.getElementById("app");
let message: { text: string; error: boolean } | null = null;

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
  message = response.ok ? { text: success, error: false } : { text: response.error, error: true };
  await render();
}

async function addTab(tabId: number, projectLabel?: string): Promise<void> {
  const req: PanelRequest = projectLabel === undefined ? { cmd: "add_tab", tabId } : { cmd: "add_tab", tabId, projectLabel };
  await run(req, "Tab sent to Speedwave.");
}

async function addThisTab(projectLabel?: string): Promise<void> {
  const [tab] = await chrome.tabs.query({ active: true, currentWindow: true });
  if (tab?.id === undefined) {
    message = { text: "No active tab in this window.", error: true };
    await render();
    return;
  }
  await addTab(tab.id, projectLabel);
}

function button(label: string, enabled: boolean, onClick: () => Promise<void>): HTMLButtonElement {
  const node = el("button", label);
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

  const children: HTMLElement[] = [el("h1", "Speedwave")];

  children.push(el("h2", "Connection"));
  children.push(el("p", STATE_TEXT[link.state]));
  if (link.state === "code" && link.code !== null) {
    children.push(el("p", formatCode(link.code), "code"));
    children.push(el("p", "Check that Speedwave Desktop shows the pairing request, then type the code there.", "muted"));
  }
  if (link.error === "NO_PROJECT") {
    children.push(el("p", "The project in Speedwave Desktop changed. Check the project below and add the tab again.", "error"));
  } else if (link.error === "ORIGIN_DENIED_FIXED") {
    children.push(el("p", "This site cannot be added to a session.", "error"));
  } else if (link.error !== null) {
    children.push(el("p", `Error code: ${link.error}`, "error"));
  }
  if (link.state === "unpaired") {
    children.push(button("Pair with Speedwave Desktop", true, () => run({ cmd: "pair" }, "Pairing started.")));
  } else if (link.state !== "ready" && link.state !== "code" && link.state !== "pairing") {
    const label = link.state === "host_missing" ? "Check again" : "Connect again";
    children.push(button(label, true, () => run({ cmd: "connect" }, "Connecting.")));
  }

  children.push(el("h2", "Session"));
  if (waiting) {
    children.push(el("p", "Waiting for Speedwave Desktop to open a session.", "muted"));
  } else if (session === null) {
    children.push(el("p", "No session. Adding a tab asks Speedwave Desktop to open one for the active project.", "muted"));
  } else {
    children.push(el("p", `Project: ${session.projectLabel}`));
    if (session.halted) {
      children.push(el("p", "Stopped. The agent cannot read the tabs until you resume.", "error"));
    }
  }
  if (session === null) {
    const refusal = addRefusal(link, active);
    const label = typeof active === "string" ? `Add this tab to ${active}` : "Add this tab";
    children.push(button(label, refusal === null && !waiting, () => addThisTab(active ?? undefined)));
    if (refusal !== null) {
      children.push(el("p", refusal, "muted"));
    }
  } else {
    children.push(button("Add this tab", link.state === "ready" && !session.halted, () => addThisTab()));
  }

  if (session !== null) {
    const list = el("ul");
    if (session.tabs.length === 0) {
      list.append(el("li", `Add tabs to the Speedwave: ${session.projectLabel} session.`, "muted"));
    }
    for (const tab of session.tabs) {
      const item = el("li");
      item.append(el("div", `${tab.ref}: ${tab.title}`, "tab-title"), el("div", tab.origin, "muted"));
      if (tab.paused) {
        item.append(el("div", "Paused by another extension", "error"));
      }
      list.append(item);
    }
    children.push(list);

    const controls = el("div", undefined, "controls");
    controls.append(
      session.halted
        ? button("Resume", true, () => run({ cmd: "resume" }, "Resumed."))
        : button("Stop", true, () => run({ cmd: "stop" }, "Stopped.")),
      button("End", true, () => run({ cmd: "end" }, "Session ended.")),
    );
    children.push(controls);

    if (session.downloadBlocked) {
      children.push(
        el("p", "A download started while the agent was working was cancelled. If you started it, start it again.", "error"),
      );
    }

    for (const origin of session.sitesNotAdded) {
      children.push(
        el(
          "p",
          `Speedwave Desktop did not add ${new URL(origin).host} to the project's sites. The list may be full; remove a site in Speedwave Desktop.`,
          "error",
        ),
      );
    }

    if (session.consents.length > 0) {
      children.push(el("h2", "Sites waiting for your approval"));
      const consents = el("ul");
      for (const consent of session.consents) {
        consents.append(consentItem(consent, session.projectLabel, link.state === "ready"));
      }
      children.push(consents);
    }

    if (session.offered.length > 0) {
      children.push(el("h2", "Offered tabs"));
      children.push(
        el("p", "Tabs opened from the session or moved to another site. The agent cannot read them until you add them.", "muted"),
      );
      const offered = el("ul");
      for (const tab of session.offered) {
        const item = el("li");
        item.append(
          el("div", tab.origin ?? "Opened from a session tab", "tab-title"),
          button("Add", link.state === "ready" && !session.halted, () => addTab(tab.tabId)),
        );
        offered.append(item);
      }
      children.push(offered);
    }
  }

  if (message !== null) {
    children.push(el("p", message.text, message.error ? "error" : "muted"));
  }
  root.replaceChildren(...children);
}

function consentItem(consent: PendingConsent, projectLabel: string, connected: boolean): HTMLLIElement {
  const item = el("li");
  item.append(el("div", new URL(consent.origin).host, "consent-host"), el("div", consent.origin, "muted"));
  item.append(el("div", `Project: ${projectLabel}`));
  if (consent.mode === "ask") {
    item.append(el("p", "Read the site name before you approve.", "muted"));
  }
  const controls = el("div", undefined, "controls");
  controls.append(
    button("Allow", connected, () => run({ cmd: "consent", origin: consent.origin, allow: true }, "Site allowed.")),
    button("Deny", true, () => run({ cmd: "consent", origin: consent.origin, allow: false }, "Site declined for this session.")),
  );
  item.append(controls);
  return item;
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

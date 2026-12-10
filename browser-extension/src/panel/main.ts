import { SESSION_KEYS, type LinkState, type LinkStatus, type PanelRequest, type PanelResponse, type SessionState } from "../shared/types.ts";

const STATE_TEXT: Record<LinkState, string> = {
  disconnected: "Not connected to Speedwave Desktop.",
  connecting: "Connecting to Speedwave Desktop...",
  host_missing: "Speedwave Desktop is not installed for this browser. Turn on the browser integration in Speedwave Desktop.",
  host_forbidden: "Speedwave Desktop does not accept this build of the extension.",
  desktop_unavailable: "Speedwave Desktop is not running.",
  unpaired: "Connected. This browser is not paired with Speedwave Desktop yet.",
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

async function addThisTab(): Promise<void> {
  const [tab] = await chrome.tabs.query({ active: true, currentWindow: true });
  if (tab?.id === undefined) {
    message = { text: "No active tab in this window.", error: true };
    await render();
    return;
  }
  await run({ cmd: "add_tab", tabId: tab.id }, "Tab sent to Speedwave.");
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
  const items = await chrome.storage.session.get([SESSION_KEYS.link, SESSION_KEYS.session, SESSION_KEYS.pendingTabs]);
  const link = (items[SESSION_KEYS.link] as LinkStatus | undefined) ?? { state: "disconnected", code: null, error: null };
  const session = (items[SESSION_KEYS.session] as SessionState | undefined) ?? null;
  const waiting = session === null && items[SESSION_KEYS.pendingTabs] !== undefined;

  const children: HTMLElement[] = [el("h1", "Speedwave")];

  children.push(el("h2", "Connection"));
  children.push(el("p", STATE_TEXT[link.state]));
  if (link.state === "code" && link.code !== null) {
    children.push(el("p", formatCode(link.code), "code"));
    children.push(el("p", "Check that Speedwave Desktop shows the pairing request, then type the code there.", "muted"));
  }
  if (link.error !== null) {
    children.push(el("p", `Error code: ${link.error}`, "error"));
  }
  if (link.state === "unpaired") {
    children.push(button("Pair with Speedwave Desktop", true, () => run({ cmd: "pair" }, "Pairing started.")));
  } else if (link.state !== "ready" && link.state !== "code" && link.state !== "pairing") {
    children.push(button("Connect again", true, () => run({ cmd: "connect" }, "Connecting.")));
  }

  children.push(el("h2", "Session"));
  if (waiting) {
    children.push(el("p", "Waiting for Speedwave Desktop to open a session.", "muted"));
  } else if (session === null) {
    children.push(el("p", "No session. Adding a tab asks Speedwave Desktop to open one for the active project.", "muted"));
  } else {
    children.push(el("p", `Project: ${session.projectLabel}`));
  }
  children.push(button("Add this tab", link.state === "ready" && !waiting, addThisTab));

  if (session !== null) {
    const list = el("ul");
    if (session.tabs.length === 0) {
      list.append(el("li", "No tabs in the session yet.", "muted"));
    }
    for (const tab of session.tabs) {
      const item = el("li");
      item.append(el("div", `${tab.ref}: ${tab.title}`, "tab-title"), el("div", tab.origin, "muted"));
      list.append(item);
    }
    children.push(list);
  }

  if (message !== null) {
    children.push(el("p", message.text, message.error ? "error" : "muted"));
  }
  root.replaceChildren(...children);
}

chrome.storage.session.onChanged.addListener(() => {
  void render();
});

void render();
void request({ cmd: "connect" });

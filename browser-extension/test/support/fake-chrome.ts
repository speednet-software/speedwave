type Listener<A extends unknown[]> = (...args: A) => void;

class FakeEvent<A extends unknown[]> {
  readonly listeners: Listener<A>[] = [];
  addListener(listener: Listener<A>): void {
    this.listeners.push(listener);
  }
  fire(...args: A): void {
    for (const listener of this.listeners) {
      listener(...args);
    }
  }
}

class FakeStorageArea {
  readonly data = new Map<string, unknown>();
  readonly onChanged = new FakeEvent<[Record<string, unknown>]>();

  async get(keys: string | string[] | null): Promise<Record<string, unknown>> {
    const wanted = keys === null ? [...this.data.keys()] : Array.isArray(keys) ? keys : [keys];
    const out: Record<string, unknown> = {};
    for (const key of wanted) {
      if (this.data.has(key)) {
        out[key] = structuredClone(this.data.get(key));
      }
    }
    return out;
  }

  async set(items: Record<string, unknown>): Promise<void> {
    for (const [key, value] of Object.entries(items)) {
      this.data.set(key, structuredClone(value));
    }
    this.onChanged.fire(items);
  }

  async remove(keys: string | string[]): Promise<void> {
    for (const key of Array.isArray(keys) ? keys : [keys]) {
      this.data.delete(key);
    }
    this.onChanged.fire({});
  }
}

export class FakePortEnd {
  readonly onMessage = new FakeEvent<[unknown]>();
  readonly onDisconnect = new FakeEvent<[]>();
  peer: FakePortEnd | null = null;
  connected = true;

  postMessage(message: unknown): void {
    if (!this.connected) {
      throw new Error("Attempting to use a disconnected port object");
    }
    const copy: unknown = JSON.parse(JSON.stringify(message));
    const peer = this.peer;
    setImmediate(() => peer?.onMessage.fire(copy));
  }

  disconnect(): void {
    if (!this.connected) {
      return;
    }
    this.connected = false;
    const peer = this.peer;
    if (peer?.connected === true) {
      peer.connected = false;
      setImmediate(() => peer.onDisconnect.fire());
    }
  }
}

export interface FakeTab {
  id: number;
  windowId: number;
  active: boolean;
  incognito: boolean;
  groupId: number;
  url: string;
  title: string;
}

export interface FakeTarget {
  id: string;
  type: string;
  url: string;
  attached: boolean;
  tabId?: number;
}

export interface FakeAlarm {
  name: string;
  periodInMinutes?: number;
  delayInMinutes?: number;
}

export interface CdpCall {
  tabId: number;
  sessionId?: string;
  method: string;
  params: Record<string, unknown>;
}

export interface FakeFrameTarget {
  sessionId: string;
  targetId: string;
  type: string;
  url: string;
  parent: string | null;
}

export type DebuggerSource = { tabId?: number; sessionId?: string };

export interface PausedRequest {
  tabId: number;
  requestId: string;
  url: string;
  stage: "request" | "response";
  decision: "continue" | "fail" | "pending";
  errorReason?: string;
}

export interface FakeDownload {
  id: number;
  url: string;
  finalUrl?: string;
  referrer?: string;
}

export interface FakeChrome {
  chrome: Record<string, unknown>;
  session: FakeStorageArea;
  local: FakeStorageArea;
  tabs: Map<number, FakeTab>;
  groupTitles: Map<number, string>;
  groupColors: Map<number, string>;
  attached: Set<number>;
  attachFailures: Map<number, string>;
  attachCalls: number[];
  targets: FakeTarget[];
  badge: string;
  alarms: Map<string, FakeAlarm>;
  cdpCalls: CdpCall[];
  snapshots: Map<number, unknown>;
  sessionSnapshots: Map<string, unknown>;
  frameTrees: Map<string, unknown>;
  frameTargets: Map<number, FakeFrameTarget[]>;
  cdpErrors: Map<string, { code: number; message: string }>;
  cdp: Map<string, (call: CdpCall) => unknown>;
  windows: Map<number, { id: number; state: string }>;
  hung: Set<number>;
  failingMethods: Set<string>;
  attachGates: Map<number, Promise<void>>;
  nativeConnections: { name: string; extensionEnd: FakePortEnd; hostEnd: FakePortEnd }[];
  onRemoved: FakeEvent<[number]>;
  onUpdated: FakeEvent<[number, Record<string, unknown>]>;
  onCreated: FakeEvent<[{ id: number; openerTabId?: number; groupId: number }]>;
  onGroupRemoved: FakeEvent<[{ id: number }]>;
  onDetach: FakeEvent<[{ tabId?: number }, string]>;
  onAlarm: FakeEvent<[{ name: string }]>;
  onEvent: FakeEvent<[DebuggerSource, string, Record<string, unknown> | undefined]>;
  addTab(tab: Partial<FakeTab> & { id: number }): FakeTab;
  openFrom(openerTabId: number, tab: Partial<FakeTab> & { id: number }): FakeTab;
  closeTab(id: number): void;
  setGroup(id: number, groupId: number): void;
  detachFromOutside(tabId: number, reason: string): void;
  failPendingCommands(): void;
  redirects: Map<string, string>;
  attachments: Set<string>;
  fetchEnabled: Set<number>;
  pageEnabled: Set<number>;
  paused: PausedRequest[];
  createdTabs: { id: number; windowId?: number; active?: boolean; url?: string; openerTabId?: number }[];
  load(tabId: number, url: string): Promise<{ frameId: string; loaderId: string; errorText?: string }>;
  onDeterminingFilename: FakeEvent<[FakeDownload, () => void]>;
  cancelled: number[];
  download(item: FakeDownload): Promise<"suggested" | "cancelled">;
}

export function installFakeChrome(extensionId = "idfhaokoogcmdgjaippibfcflfaoafda"): FakeChrome {
  const session = new FakeStorageArea();
  const local = new FakeStorageArea();
  const tabs = new Map<number, FakeTab>();
  const groupTitles = new Map<number, string>();
  const attached = new Set<number>();
  const attachFailures = new Map<number, string>();
  const attachCalls: number[] = [];
  const targets: FakeTarget[] = [];
  const groupColors = new Map<number, string>();
  const alarms = new Map<string, FakeAlarm>();
  const pendingCommands = new Map<number, ((error: Error) => void)[]>();
  const cdpCalls: CdpCall[] = [];
  const snapshots = new Map<number, unknown>();
  const sessionSnapshots = new Map<string, unknown>();
  const frameTrees = new Map<string, unknown>();
  const frameTargets = new Map<number, FakeFrameTarget[]>();
  const cdpErrors = new Map<string, { code: number; message: string }>();
  const cdp = new Map<string, (call: CdpCall) => unknown>();
  const windows = new Map<number, { id: number; state: string }>();
  const onEvent = new FakeEvent<[DebuggerSource, string, Record<string, unknown> | undefined]>();
  const hung = new Set<number>();
  const failingMethods = new Set<string>();
  const attachGates = new Map<number, Promise<void>>();
  const nativeConnections: FakeChrome["nativeConnections"] = [];
  const onRemoved = new FakeEvent<[number]>();
  const onUpdated = new FakeEvent<[number, Record<string, unknown>]>();
  const onDetach = new FakeEvent<[{ tabId?: number }, string]>();
  const onCreated = new FakeEvent<[{ id: number; openerTabId?: number; groupId: number }]>();
  const onGroupRemoved = new FakeEvent<[{ id: number }]>();
  const onAlarm = new FakeEvent<[{ name: string }]>();
  let nextGroup = 100;
  let nextTab = 1000;
  let nextRequest = 0;
  const redirects = new Map<string, string>();
  const attachments = new Set<string>();
  const fetchEnabled = new Set<number>();
  const pageEnabled = new Set<number>();
  const paused: PausedRequest[] = [];
  const decisions = new Map<string, (decision: "continue" | "fail") => void>();
  const createdTabs: FakeChrome["createdTabs"] = [];
  const onDeterminingFilename = new FakeEvent<[FakeDownload, () => void]>();
  const cancelled: number[] = [];

  const pause = (tabId: number, url: string, stage: "request" | "response"): Promise<"continue" | "fail"> => {
    const requestId = `R${++nextRequest}`;
    const record: PausedRequest = { tabId, requestId, url, stage, decision: "pending" };
    paused.push(record);
    const decided = new Promise<"continue" | "fail">((resolve) => decisions.set(requestId, resolve));
    const params: Record<string, unknown> = { requestId, request: { url, method: "GET" }, frameId: "main", resourceType: "Document" };
    if (stage === "response") {
      params["responseStatusCode"] = redirects.has(url) ? 302 : 200;
      params["responseHeaders"] = attachments.has(url) ? [{ name: "Content-Disposition", value: "attachment; filename=f.zip" }] : [];
    }
    setImmediate(() => onEvent.fire({ tabId }, "Fetch.requestPaused", params));
    return decided;
  };

  const decide = (params: Record<string, unknown>, decision: "continue" | "fail"): void => {
    const requestId = String(params["requestId"]);
    const record = paused.find((p) => p.requestId === requestId);
    if (record !== undefined) {
      record.decision = decision;
      if (typeof params["errorReason"] === "string") {
        record.errorReason = params["errorReason"];
      }
    }
    decisions.get(requestId)?.(decision);
    decisions.delete(requestId);
  };

  const load = async (tabId: number, url: string): Promise<{ frameId: string; loaderId: string; errorText?: string }> => {
    let current = url;
    for (;;) {
      if (fetchEnabled.has(tabId)) {
        for (const stage of ["request", "response"] as const) {
          if ((await pause(tabId, current, stage)) === "fail") {
            return { frameId: "main", loaderId: "L", errorText: "net::ERR_BLOCKED_BY_CLIENT" };
          }
        }
      }
      const next = redirects.get(current);
      if (next === undefined) {
        break;
      }
      current = next;
    }
    const tab = tabs.get(tabId);
    if (tab !== undefined) {
      tab.url = current;
      onUpdated.fire(tabId, { status: "loading" });
    }
    if (pageEnabled.has(tabId)) {
      setImmediate(() => {
        onEvent.fire({ tabId }, "Page.frameNavigated", { frame: { id: "main", url: current, loaderId: "L" } });
        setImmediate(() => onEvent.fire({ tabId }, "Page.loadEventFired", { timestamp: 1 }));
      });
    }
    return { frameId: "main", loaderId: "L" };
  };

  const setGroup = (id: number, groupId: number): void => {
    const tab = tabs.get(id);
    if (tab !== undefined && tab.groupId !== groupId) {
      tab.groupId = groupId;
      onUpdated.fire(id, { groupId });
    }
  };

  const chrome: Record<string, unknown> = {
    runtime: {
      id: extensionId,
      lastError: undefined,
      getURL: (path: string) => `chrome-extension://${extensionId}/${path}`,
      getManifest: () => ({ version: "0.1.0" }),
      connectNative(name: string) {
        const extensionEnd = new FakePortEnd();
        const hostEnd = new FakePortEnd();
        extensionEnd.peer = hostEnd;
        hostEnd.peer = extensionEnd;
        nativeConnections.push({ name, extensionEnd, hostEnd });
        return extensionEnd;
      },
    },
    storage: { session, local },
    action: {
      async setBadgeText(details: { text: string }) {
        fake.badge = details.text;
      },
    },
    alarms: {
      onAlarm,
      async create(name: string, info: Omit<FakeAlarm, "name">) {
        alarms.set(name, { name, ...info });
      },
      async clear(name: string) {
        return alarms.delete(name);
      },
      async get(name: string) {
        return alarms.get(name);
      },
    },
    tabs: {
      onRemoved,
      onUpdated,
      onCreated,
      async get(id: number) {
        const tab = tabs.get(id);
        if (tab === undefined) {
          throw new Error(`No tab with id: ${id}.`);
        }
        return { id: tab.id, windowId: tab.windowId, active: tab.active, incognito: tab.incognito, groupId: tab.groupId };
      },
      async query() {
        return [...tabs.values()].filter((t) => t.active).map((t) => ({ id: t.id }));
      },
      async group(options: { tabIds: number[]; groupId?: number }) {
        const groupId = options.groupId ?? nextGroup++;
        if (options.groupId !== undefined && !groupTitles.has(options.groupId)) {
          throw new Error(`No group with id: ${options.groupId}.`);
        }
        groupTitles.set(groupId, groupTitles.get(groupId) ?? "");
        for (const id of options.tabIds) {
          setGroup(id, groupId);
        }
        return groupId;
      },
      async create(props: { windowId?: number; active?: boolean; url?: string; openerTabId?: number }) {
        createdTabs.push(structuredClone(props));
        const tab = fake.addTab({ id: nextTab++, windowId: props.windowId ?? 1, active: props.active ?? true, url: props.url ?? "about:blank", title: "" });
        onCreated.fire(props.openerTabId === undefined ? { id: tab.id, groupId: -1 } : { id: tab.id, openerTabId: props.openerTabId, groupId: -1 });
        return { id: tab.id, windowId: tab.windowId, active: tab.active };
      },
      async remove(id: number) {
        if (!tabs.has(id)) {
          throw new Error(`No tab with id: ${id}.`);
        }
        fake.closeTab(id);
      },
      async ungroup(ids: number | number[]) {
        for (const id of Array.isArray(ids) ? ids : [ids]) {
          setGroup(id, -1);
        }
      },
    },
    windows: {
      async get(id: number) {
        return structuredClone(windows.get(id) ?? { id, state: "normal" });
      },
    },
    downloads: {
      onDeterminingFilename,
      async cancel(id: number) {
        cancelled.push(id);
      },
    },
    tabGroups: {
      onRemoved: onGroupRemoved,
      async update(groupId: number, props: { title?: string; color?: string }) {
        if (props.title !== undefined) {
          groupTitles.set(groupId, props.title);
        }
        if (props.color !== undefined) {
          groupColors.set(groupId, props.color);
        }
      },
    },
    debugger: {
      onDetach,
      onEvent,
      async attach(target: { tabId: number }, version: string) {
        if (version !== "1.3") {
          throw new Error("unexpected protocol version");
        }
        attachCalls.push(target.tabId);
        await attachGates.get(target.tabId);
        const failure = attachFailures.get(target.tabId);
        if (failure !== undefined) {
          throw new Error(failure);
        }
        if (attached.has(target.tabId)) {
          throw new Error("Another debugger is already attached to the tab with id: " + target.tabId);
        }
        attached.add(target.tabId);
      },
      async detach(target: { tabId: number }) {
        if (!attached.delete(target.tabId)) {
          throw new Error("Debugger is not attached to the tab with id: " + target.tabId);
        }
      },
      async sendCommand(target: DebuggerSource, method: string, params: Record<string, unknown> = {}) {
        const tabId = target.tabId ?? -1;
        const call: CdpCall =
          target.sessionId === undefined ? { tabId, method, params } : { tabId, sessionId: target.sessionId, method, params };
        cdpCalls.push(call);
        if (!attached.has(tabId)) {
          throw new Error("Debugger is not attached to the tab with id: " + tabId);
        }
        if (hung.has(tabId)) {
          return new Promise((_, reject) => {
            pendingCommands.set(tabId, [...(pendingCommands.get(tabId) ?? []), reject]);
          });
        }
        if (failingMethods.has(method)) {
          throw new Error(`${method} failed`);
        }
        const error = cdpErrors.get(`${target.sessionId ?? tabId}:${method}`) ?? cdpErrors.get(target.sessionId ?? "");
        if (error !== undefined) {
          throw new Error(JSON.stringify(error));
        }
        const override = cdp.get(method);
        if (override !== undefined) {
          return override(call);
        }
        const tab = tabs.get(tabId);
        if (method === "Target.getTargetInfo" && tab !== undefined && target.sessionId === undefined) {
          return { targetInfo: { targetId: "T", type: "page", url: tab.url, title: tab.title, attached: true } };
        }
        if (method === "Target.setAutoAttach") {
          if (params["autoAttach"] === true) {
            for (const frame of frameTargets.get(tabId) ?? []) {
              if (frame.parent === (target.sessionId ?? null)) {
                const source: DebuggerSource = frame.parent === null ? { tabId } : { tabId, sessionId: frame.parent };
                onEvent.fire(source, "Target.attachedToTarget", {
                  sessionId: frame.sessionId,
                  targetInfo: { targetId: frame.targetId, type: frame.type, url: frame.url, title: "", attached: true },
                  waitingForDebugger: false,
                });
              }
            }
          }
          return {};
        }
        if (method === "DOMSnapshot.captureSnapshot") {
          const snapshot = target.sessionId === undefined ? snapshots.get(tabId) : sessionSnapshots.get(target.sessionId);
          if (snapshot !== undefined) {
            return structuredClone(snapshot);
          }
        }
        if (method === "Page.enable") {
          pageEnabled.add(tabId);
          return {};
        }
        if (method === "Fetch.enable") {
          fetchEnabled.add(tabId);
          return {};
        }
        if (method === "Fetch.disable") {
          fetchEnabled.delete(tabId);
          for (const record of paused.filter((p) => p.tabId === tabId && p.decision === "pending")) {
            decide({ requestId: record.requestId }, "continue");
          }
          return {};
        }
        if (method === "Fetch.continueRequest" || method === "Fetch.failRequest") {
          decide(params, method === "Fetch.continueRequest" ? "continue" : "fail");
          return {};
        }
        if (method === "Page.navigate") {
          return load(tabId, String(params["url"]));
        }
        if (method === "Input.dispatchMouseEvent") {
          return {};
        }
        if (method === "Page.getFrameTree") {
          return structuredClone(frameTrees.get(target.sessionId ?? String(tabId)) ?? { frameTree: { frame: { id: "main", loaderId: "L" } } });
        }
        throw new Error(`unexpected CDP call ${method}`);
      },
      async getTargets() {
        return structuredClone(targets);
      },
    },
  };
  (globalThis as { chrome?: unknown }).chrome = chrome;

  const fake: FakeChrome = {
    chrome,
    session,
    local,
    tabs,
    groupTitles,
    groupColors,
    attached,
    attachFailures,
    attachCalls,
    targets,
    badge: "",
    alarms,
    cdpCalls,
    snapshots,
    sessionSnapshots,
    frameTrees,
    frameTargets,
    cdpErrors,
    cdp,
    windows,
    hung,
    failingMethods,
    attachGates,
    nativeConnections,
    redirects,
    attachments,
    fetchEnabled,
    pageEnabled,
    paused,
    createdTabs,
    load,
    onDeterminingFilename,
    cancelled,
    async download(item) {
      let suggested = false;
      const suggest = (): void => {
        suggested = true;
      };
      const results = onDeterminingFilename.listeners.map((listener) => (listener as (...a: unknown[]) => unknown)(item, suggest));
      if (!results.includes(true)) {
        suggested = true;
      }
      await waitFor(() => suggested || cancelled.includes(item.id));
      return cancelled.includes(item.id) ? "cancelled" : "suggested";
    },
    onRemoved,
    onUpdated,
    onCreated,
    onGroupRemoved,
    onDetach,
    onAlarm,
    onEvent,
    setGroup,
    addTab(partial) {
      const tab: FakeTab = {
        windowId: 1,
        active: false,
        incognito: false,
        groupId: -1,
        url: "https://example.com/",
        title: "Example",
        ...partial,
      };
      tabs.set(tab.id, tab);
      return tab;
    },
    openFrom(openerTabId, partial) {
      const tab = fake.addTab({ groupId: tabs.get(openerTabId)?.groupId ?? -1, ...partial });
      onCreated.fire({ id: tab.id, openerTabId, groupId: tab.groupId });
      return tab;
    },
    detachFromOutside(tabId, reason) {
      attached.delete(tabId);
      for (const reject of pendingCommands.get(tabId) ?? []) {
        reject(new Error("Detached while handling command."));
      }
      pendingCommands.delete(tabId);
      onDetach.fire({ tabId }, reason);
    },
    failPendingCommands() {
      for (const rejects of pendingCommands.values()) {
        for (const reject of rejects) {
          reject(new Error("Detached while handling command."));
        }
      }
      pendingCommands.clear();
    },
    closeTab(id) {
      tabs.delete(id);
      if (attached.delete(id)) {
        onDetach.fire({ tabId: id }, "target_closed");
      }
      onRemoved.fire(id);
    },
  };
  return fake;
}

export async function waitFor(predicate: () => boolean | Promise<boolean>, timeoutMs = 3000): Promise<void> {
  const deadline = Date.now() + timeoutMs;
  while (!(await predicate())) {
    if (Date.now() > deadline) {
      throw new Error("timed out waiting for condition");
    }
    await new Promise((resolve) => setTimeout(resolve, 2));
  }
}

export class MemoryKeyStore {
  key: CryptoKey | null = null;
  async load(): Promise<CryptoKey | null> {
    return this.key;
  }
  async save(key: CryptoKey): Promise<void> {
    this.key = key;
  }
  async remove(): Promise<void> {
    this.key = null;
  }
}

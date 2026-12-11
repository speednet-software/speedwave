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

export interface FakeChrome {
  chrome: Record<string, unknown>;
  session: FakeStorageArea;
  local: FakeStorageArea;
  tabs: Map<number, FakeTab>;
  groupTitles: Map<number, string>;
  attached: Set<number>;
  cdpCalls: { tabId: number; method: string; params: unknown }[];
  snapshots: Map<number, unknown>;
  hung: Set<number>;
  attachGates: Map<number, Promise<void>>;
  nativeConnections: { name: string; extensionEnd: FakePortEnd; hostEnd: FakePortEnd }[];
  onRemoved: FakeEvent<[number]>;
  onUpdated: FakeEvent<[number, Record<string, unknown>]>;
  onDetach: FakeEvent<[{ tabId?: number }, string]>;
  addTab(tab: Partial<FakeTab> & { id: number }): FakeTab;
  closeTab(id: number): void;
  setGroup(id: number, groupId: number): void;
}

export function installFakeChrome(extensionId = "idfhaokoogcmdgjaippibfcflfaoafda"): FakeChrome {
  const session = new FakeStorageArea();
  const local = new FakeStorageArea();
  const tabs = new Map<number, FakeTab>();
  const groupTitles = new Map<number, string>();
  const attached = new Set<number>();
  const cdpCalls: FakeChrome["cdpCalls"] = [];
  const snapshots = new Map<number, unknown>();
  const hung = new Set<number>();
  const attachGates = new Map<number, Promise<void>>();
  const nativeConnections: FakeChrome["nativeConnections"] = [];
  const onRemoved = new FakeEvent<[number]>();
  const onUpdated = new FakeEvent<[number, Record<string, unknown>]>();
  const onDetach = new FakeEvent<[{ tabId?: number }, string]>();
  let nextGroup = 100;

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
    tabs: {
      onRemoved,
      onUpdated,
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
      async ungroup(ids: number | number[]) {
        for (const id of Array.isArray(ids) ? ids : [ids]) {
          setGroup(id, -1);
        }
      },
    },
    tabGroups: {
      async update(groupId: number, props: { title?: string }) {
        if (props.title !== undefined) {
          groupTitles.set(groupId, props.title);
        }
      },
    },
    debugger: {
      onDetach,
      async attach(target: { tabId: number }, version: string) {
        if (version !== "1.3") {
          throw new Error("unexpected protocol version");
        }
        await attachGates.get(target.tabId);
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
      async sendCommand(target: { tabId: number }, method: string, params: unknown) {
        cdpCalls.push({ tabId: target.tabId, method, params });
        if (!attached.has(target.tabId)) {
          throw new Error("Debugger is not attached to the tab with id: " + target.tabId);
        }
        if (hung.has(target.tabId)) {
          return new Promise(() => undefined);
        }
        const tab = tabs.get(target.tabId);
        if (method === "Target.getTargetInfo" && tab !== undefined) {
          return { targetInfo: { targetId: "T", type: "page", url: tab.url, title: tab.title, attached: true } };
        }
        if (method === "DOMSnapshot.captureSnapshot" && snapshots.has(target.tabId)) {
          return structuredClone(snapshots.get(target.tabId));
        }
        throw new Error(`unexpected CDP call ${method}`);
      },
    },
  };
  (globalThis as { chrome?: unknown }).chrome = chrome;

  return {
    chrome,
    session,
    local,
    tabs,
    groupTitles,
    attached,
    cdpCalls,
    snapshots,
    hung,
    attachGates,
    nativeConnections,
    onRemoved,
    onUpdated,
    onDetach,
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
    closeTab(id) {
      tabs.delete(id);
      if (attached.delete(id)) {
        onDetach.fire({ tabId: id }, "target_closed");
      }
      onRemoved.fire(id);
    },
  };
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

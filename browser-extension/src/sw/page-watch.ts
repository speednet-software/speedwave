import type { DialogKind } from "./protocol.ts";

export interface OpenDialog {
  sessionId: string | null;
  type: DialogKind;
  message: string;
}

export interface Tracker {
  readonly dialog: Promise<OpenDialog>;
  readonly navigation: Promise<void>;
  readonly navigated: boolean;
  readonly newTab: boolean;
  stop(): void;
}

interface Watching {
  tabId: number;
  navigated: boolean;
  newTab: boolean;
  onDialog(dialog: OpenDialog): void;
  onNavigation(): void;
}

export class PageWatch {
  private readonly dialogs = new Map<number, OpenDialog>();
  private readonly watching = new Set<Watching>();

  dialog(tabId: number): OpenDialog | null {
    return this.dialogs.get(tabId) ?? null;
  }

  dialogOpened(tabId: number, dialog: OpenDialog): void {
    this.dialogs.set(tabId, dialog);
    this.each(tabId, (w) => w.onDialog(dialog));
  }

  dialogClosed(tabId: number): void {
    this.dialogs.delete(tabId);
  }

  navigated(tabId: number): void {
    this.dialogs.delete(tabId);
    this.each(tabId, (w) => {
      w.navigated = true;
      w.onNavigation();
    });
  }

  tabOpened(openerTabId: number): void {
    this.each(openerTabId, (w) => {
      w.newTab = true;
    });
  }

  forget(tabId: number): void {
    this.dialogs.delete(tabId);
  }

  track(tabId: number): Tracker {
    let onDialog: (dialog: OpenDialog) => void = () => undefined;
    let onNavigation: () => void = () => undefined;
    const dialog = new Promise<OpenDialog>((resolve) => {
      onDialog = resolve;
    });
    const navigation = new Promise<void>((resolve) => {
      onNavigation = resolve;
    });
    const watching: Watching = { tabId, navigated: false, newTab: false, onDialog, onNavigation };
    this.watching.add(watching);
    return {
      dialog,
      navigation,
      get navigated() {
        return watching.navigated;
      },
      get newTab() {
        return watching.newTab;
      },
      stop: () => {
        this.watching.delete(watching);
      },
    };
  }

  private each(tabId: number, run: (watching: Watching) => void): void {
    for (const watching of this.watching) {
      if (watching.tabId === tabId) {
        run(watching);
      }
    }
  }
}

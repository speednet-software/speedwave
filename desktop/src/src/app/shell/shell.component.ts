import {
  ChangeDetectionStrategy,
  ChangeDetectorRef,
  Component,
  computed,
  effect,
  inject,
  OnDestroy,
  OnInit,
  signal,
  untracked,
} from '@angular/core';
import { DOCUMENT } from '@angular/common';
import { Dialog } from '@angular/cdk/dialog';
import { NavigationEnd, Router, RouterOutlet } from '@angular/router';
import type { UnlistenFn } from '@tauri-apps/api/event';
import type { Subscription } from 'rxjs';
import { filter } from 'rxjs/operators';
import { ProjectSwitcherComponent } from '../project-switcher/project-switcher.component';
import { UpdateNotificationComponent } from '../update-notification/update-notification.component';
import { ChatStateService } from '../services/chat-state.service';
import { NotificationsService } from '../services/notifications.service';
import { ProjectStateService } from '../services/project-state.service';
import { SecretStoreService } from '../services/secret-store.service';
import { TabSwitcherService } from '../services/tab-switcher.service';
import { TranscriptionService } from '../services/transcription.service';
import { FeatureFlagsService } from '../services/feature-flags.service';
import { UiStateService } from '../services/ui-state.service';
import { CommandPaletteComponent } from './command-palette/command-palette.component';
import { ModalOverlayComponent } from './modal-overlay/modal-overlay.component';
import { NavRailComponent, type NavRailEntry } from './nav-rail/nav-rail.component';
import { SpinIconComponent } from '../shared/spin-icon.component';
import { CloudStorageModalComponent } from '../shared/cloudstorage-modal/cloudstorage-modal.component';
import { SecretStoreDialogComponent } from './secret-store-dialog/secret-store-dialog.component';
import { SecretStoreNoticeComponent } from './secret-store-notice/secret-store-notice.component';

const TRANSCRIPTION_ENTRY_ID = 'meeting-transcription';
const BROWSER_ENTRY_ID = 'browser';

/**
 * Application shell — hosts the icon rail, routed content, global keyboard
 * shortcuts, and the blocking overlays (loading / check-failed / restart / error).
 */
@Component({
  selector: 'app-shell',
  imports: [
    RouterOutlet,
    ProjectSwitcherComponent,
    UpdateNotificationComponent,
    NavRailComponent,
    ModalOverlayComponent,
    CommandPaletteComponent,
    SpinIconComponent,
    CloudStorageModalComponent,
    SecretStoreDialogComponent,
    SecretStoreNoticeComponent,
  ],
  changeDetection: ChangeDetectionStrategy.OnPush,
  host: { '(document:keydown)': 'onKeydown($event)' },
  template: `
    <div
      class="flex h-screen flex-col border-t border-[var(--line)] bg-[var(--bg)] text-[var(--ink)]"
    >
      @if (
        projectState.status() !== 'ready' &&
        projectState.status() !== 'auth_required' &&
        projectState.status() !== 'no_provider'
      ) {
        @if (projectState.status() === 'check_failed') {
          <div
            class="fixed inset-0 z-[9999] flex flex-col items-center justify-center bg-[var(--bg)]"
            data-testid="blocking-check-failed"
          >
            <span class="mono text-lg font-bold text-[var(--accent)]">System Check Failed</span>
            <p
              class="mono mt-4 max-w-lg whitespace-pre-line text-center text-sm text-[var(--ink-mute)]"
            >
              {{ projectState.error }}
            </p>
            <button
              type="button"
              class="mono mt-6 cursor-pointer rounded border-none bg-[var(--accent)] px-6 py-2.5 text-sm font-semibold text-[var(--on-accent)] transition-opacity hover:opacity-90"
              data-testid="check-retry-btn"
              (click)="retryCheck()"
            >
              Retry
            </button>
          </div>
        } @else if (projectState.status() === 'error') {
          <div
            class="mono flex items-center justify-between border-b border-red-500/40 bg-red-500/10 px-4 py-2 text-[13px] text-red-300"
            data-testid="blocking-error"
          >
            <span>{{ projectState.error }}</span>
            <div class="flex gap-2">
              <button
                type="button"
                class="cursor-pointer rounded border border-red-500/50 bg-transparent px-2.5 py-0.5 text-xs text-red-300"
                (click)="retry()"
              >
                Retry
              </button>
              <button
                type="button"
                class="cursor-pointer rounded border border-[var(--line)] bg-transparent px-2.5 py-0.5 text-xs text-[var(--ink-mute)]"
                (click)="dismiss()"
              >
                Dismiss
              </button>
            </div>
          </div>
        } @else {
          <div
            class="fixed inset-0 z-[9999] flex flex-col items-center justify-center bg-[var(--bg)]/[0.92]"
            role="alertdialog"
            aria-modal="true"
            [attr.aria-label]="statusMessage"
            data-testid="blocking-overlay"
          >
            <app-spin-icon class="block h-8 w-8 text-[var(--accent)]" />
            <p class="mono mt-4 text-sm text-[var(--ink)]">{{ statusMessage }}</p>
          </div>
        }
      }
      @if (projectState.restarting) {
        <div
          class="fixed inset-0 z-[900] flex items-center justify-center bg-black/75 backdrop-blur-sm"
          role="alertdialog"
          aria-modal="true"
          aria-label="Restarting containers"
          data-testid="restart-overlay"
        >
          <div
            class="w-[min(24rem,calc(100vw-2rem))] rounded border border-[var(--line-strong)] bg-[var(--bg-1)] p-5"
          >
            <div class="flex flex-col items-center">
              <app-spin-icon class="block h-8 w-8 text-[var(--accent)]" />
              <p class="mono mt-4 text-sm text-[var(--ink)]">Restarting containers...</p>
              <p class="mono mt-2 text-[11px] text-[var(--ink-mute)]">This may take a while</p>
            </div>
          </div>
        </div>
      } @else if (
        projectState.needsRestart &&
        (projectState.status() === 'ready' || projectState.status() === 'auth_required')
      ) {
        <app-modal-overlay
          [open]="true"
          kicker="⚠ restart required"
          kickerColor="amber"
          modalTitle="Container config changed"
          body="Applying this change needs a container restart. Running conversations will pause briefly."
          [inlineError]="projectState.restartError"
          primaryLabel="restart now"
          secondaryLabel="later"
          testId="restart-overlay"
          primaryTestId="restart-now-btn"
          secondaryTestId="restart-later-btn"
          inlineErrorTestId="restart-error"
          (primary)="restartContainers()"
          (secondary)="dismissRestart()"
          (closed)="dismissRestart()"
        />
      }
      @if (chat.closeRequest() !== null) {
        <app-modal-overlay
          [open]="true"
          kicker="⚠ close tab"
          kickerColor="amber"
          modalTitle="Close tab?"
          body="The agent is still working. Closing the tab stops it."
          primaryLabel="Close tab"
          secondaryLabel="Cancel"
          testId="close-tab-confirm-overlay"
          primaryTestId="close-tab-confirm-close"
          secondaryTestId="close-tab-confirm-cancel"
          (primary)="chat.confirmCloseTab()"
          (secondary)="chat.cancelCloseTab()"
          (closed)="chat.cancelCloseTab()"
        />
      }
      <app-update-notification />
      <app-secret-store-notice />

      <!-- CloudStorage TCC modal — shown when project dir is in OneDrive/Dropbox/etc. and TCC is denied -->
      <app-cloudstorage-modal
        [visible]="projectState.errorKind === 'cloudstorage_tcc_required'"
        [provider]="projectState.failureProvider"
      />

      <app-secret-store-dialog />

      <div class="flex flex-1 overflow-hidden">
        <app-nav-rail
          [entries]="visibleEntries()"
          [activeId]="activeViewId()"
          (paletteOpened)="ui.togglePalette()"
        />
        <div class="flex flex-1 flex-col overflow-hidden">
          <main class="flex min-h-0 flex-1 flex-col overflow-hidden">
            <router-outlet />
          </main>
        </div>
      </div>

      <!-- Project switcher dropdown — anchored to viewport, toggled by chat header / palette. -->
      <app-project-switcher />

      <!-- Command palette modal — ⌘K opens, ESC (handled in shell) closes. -->
      <app-command-palette />
    </div>
  `,
})
export class ShellComponent implements OnInit, OnDestroy {
  readonly projectState = inject(ProjectStateService);
  readonly ui = inject(UiStateService);
  protected readonly chat = inject(ChatStateService);
  private readonly transcription = inject(TranscriptionService);
  private readonly flags = inject(FeatureFlagsService);
  private readonly tabSwitcher = inject(TabSwitcherService);
  private readonly document = inject(DOCUMENT);
  private readonly dialogs = inject(Dialog);
  private cdr = inject(ChangeDetectorRef);
  private router = inject(Router);
  private readonly notifications = inject(NotificationsService);
  private readonly secretStore = inject(SecretStoreService);
  private unsubscribe: (() => void) | null = null;
  private routerSub: Subscription | null = null;
  private stopNotificationRouting: UnlistenFn | null = null;
  private stopTabSwitchKeys: (() => void) | null = null;
  private destroyed = false;

  /** Catalog of every nav entry — order matches the rail top-down. */
  private readonly entryCatalog: readonly NavRailEntry[] = [
    { id: 'chat', label: 'Chat', route: '/chat', iconName: 'message-circle', shortcut: '⌘1' },
    {
      id: 'integrations',
      label: 'Integrations',
      route: '/integrations',
      iconName: 'code',
      shortcut: '⌘2',
    },
    {
      id: 'plugins',
      label: 'Plugins',
      route: '/plugins',
      iconName: 'cube',
      shortcut: '⌘3',
    },
    {
      id: TRANSCRIPTION_ENTRY_ID,
      label: 'Meeting transcription',
      route: '/meeting-transcription',
      iconName: 'microphone',
      shortcut: '⌘4',
    },
    {
      id: 'usage',
      label: 'LLM usage',
      route: '/usage',
      iconName: 'chart',
      shortcut: '⌘5',
    },
    {
      id: BROWSER_ENTRY_ID,
      label: 'Browser',
      route: '/browser',
      iconName: 'globe',
      shortcut: '⌘6',
    },
    {
      id: 'settings',
      label: 'Settings',
      route: '/settings',
      iconName: 'settings',
      shortcut: '⌘,',
    },
    { id: 'logs', label: 'Logs & Health', route: '/logs', iconName: 'document', shortcut: '⌘L' },
  ];

  private readonly currentUrlSignal = signal<string>(this.router.url);

  readonly visibleEntries = computed<readonly NavRailEntry[]>(() => {
    const recording = this.transcription.recording();
    const browser = this.flags.enabled('browser');
    return this.entryCatalog
      .filter((e) => browser || e.id !== BROWSER_ENTRY_ID)
      .map((e) => (e.id === TRANSCRIPTION_ENTRY_ID ? { ...e, recording } : e));
  });

  /** Active entry id derived from the current router URL — used by the rail. */
  readonly activeViewId = computed(() => {
    const url = this.currentUrlSignal();
    const sorted = [...this.entryCatalog].sort((a, b) => b.route.length - a.route.length);
    const match = sorted.find((v) => url.startsWith(v.route));
    return match?.id ?? '';
  });

  /** Human-readable copy for the blocking overlay, keyed off projectState.status. */
  get statusMessage(): string {
    switch (this.projectState.status()) {
      case 'loading':
        return 'Loading...';
      case 'system_check':
        return 'Running system checks...';
      case 'checking':
        return 'Checking containers...';
      case 'starting':
        return 'Starting containers...';
      case 'switching':
        return 'Switching project...';
      case 'rebuilding':
        return 'Rebuilding container images...';
      case 'no_provider':
        return 'No LLM provider selected.';
      default:
        return '';
    }
  }

  /** Re-reads the secret store status whenever the active project changes. */
  constructor() {
    effect(() => {
      if (this.projectState.activeProject() === null) return;
      untracked(() => {
        void this.secretStore.refresh();
      });
    });
  }

  /** Bootstraps project state, tracks the current URL and routes notification clicks. */
  ngOnInit(): void {
    this.projectState.init();
    this.unsubscribe = this.projectState.onChange(() => {
      this.cdr.markForCheck();
    });
    this.routerSub = this.router.events
      .pipe(filter((e): e is NavigationEnd => e instanceof NavigationEnd))
      .subscribe((e) => this.currentUrlSignal.set(e.urlAfterRedirects));
    void this.routeNotificationClicks();
    this.routeTabSwitchKeys();
  }

  /**
   * Global keyboard shortcuts.
   * @param event - keyboard event; consumed via preventDefault on every match.
   */
  onKeydown(event: KeyboardEvent): void {
    const cmd = event.metaKey || event.ctrlKey;
    const key = event.key;

    if (key === 'Escape') {
      let consumed = false;
      if (this.ui.paletteOpen()) {
        this.ui.closePalette();
        consumed = true;
      }
      if (this.ui.projectSwitcherOpen()) {
        this.ui.closeProjectSwitcher();
        consumed = true;
      }
      if (consumed) {
        event.preventDefault();
      }
      return;
    }

    if (!cmd) return;

    switch (key.toLowerCase()) {
      case 'k':
        event.preventDefault();
        this.ui.togglePalette();
        return;
      case 'b':
        event.preventDefault();
        this.ui.toggleSidebar();
        return;
      case '1':
        event.preventDefault();
        void this.router.navigateByUrl('/chat');
        return;
      case '2':
        event.preventDefault();
        void this.router.navigateByUrl('/integrations');
        return;
      case '3':
        event.preventDefault();
        void this.router.navigateByUrl('/plugins');
        return;
      case '4':
        event.preventDefault();
        void this.router.navigateByUrl('/meeting-transcription');
        return;
      case '5':
        event.preventDefault();
        void this.router.navigateByUrl('/usage');
        return;
      case '6':
        if (this.flags.enabled('browser')) {
          event.preventDefault();
          void this.router.navigateByUrl('/browser');
        }
        return;
      case ',':
        event.preventDefault();
        void this.router.navigateByUrl('/settings');
        return;
      case 'l':
        event.preventDefault();
        void this.router.navigateByUrl('/logs');
        return;
      case 'f':
        if (this.chatViewReady()) {
          event.preventDefault();
          this.ui.requestFind();
        }
        return;
      case 'r':
        if (this.chatViewReady()) {
          event.preventDefault();
          this.ui.requestRestart();
        }
        return;
      case 't':
      case 'n':
        if (this.chat.canOpenTab()) {
          event.preventDefault();
          void this.chat.openTab();
        }
        return;
      case 'w':
        if (this.chat.tabs().size > 1 || this.chat.closeRequest() !== null) {
          event.preventDefault();
          if (this.chat.closeRequest() === null) {
            void this.chat.requestCloseTab(this.chat.activeTabId());
          }
        }
        return;
      default:
        return;
    }
  }

  /** Retries the container lifecycle (used by the error banner). */
  retry(): void {
    void this.projectState.retry();
  }

  /** Retries the system check (prereqs + security) on check_failed. */
  retryCheck(): void {
    this.projectState.ensureContainersRunning();
  }

  /** Triggers a container restart from the restart-required overlay. */
  restartContainers(): void {
    this.projectState.restartContainers(this.projectState.activeProject());
  }

  /** Dismisses the restart-required overlay without restarting. */
  dismissRestart(): void {
    this.projectState.dismissRestart();
  }

  /** Clears the active error banner. */
  async dismiss(): Promise<void> {
    await this.projectState.dismissError();
    this.cdr.markForCheck();
  }

  /** Tears down the projectState, router, notification-click and Ctrl+Tab key subscriptions. */
  ngOnDestroy(): void {
    this.destroyed = true;
    this.stopNotificationRouting?.();
    this.stopNotificationRouting = null;
    this.stopTabSwitchKeys?.();
    this.stopTabSwitchKeys = null;
    if (this.unsubscribe) {
      this.unsubscribe();
      this.unsubscribe = null;
    }
    if (this.routerSub) {
      this.routerSub.unsubscribe();
      this.routerSub = null;
    }
  }

  private async routeNotificationClicks(): Promise<void> {
    try {
      const stop = await this.notifications.listenForActivation();
      if (this.destroyed) stop();
      else this.stopNotificationRouting = stop;
    } catch {}
  }

  private routeTabSwitchKeys(): void {
    const keydown = (event: KeyboardEvent): void => this.routeTabSwitchKeydown(event);
    const keyup = (event: KeyboardEvent): void => {
      if (event.key === 'Control' && this.tabSwitcher.active()) this.tabSwitcher.commit();
    };
    this.document.addEventListener('keydown', keydown, true);
    this.document.addEventListener('keyup', keyup, true);
    this.stopTabSwitchKeys = () => {
      this.document.removeEventListener('keydown', keydown, true);
      this.document.removeEventListener('keyup', keyup, true);
    };
  }

  private routeTabSwitchKeydown(event: KeyboardEvent): void {
    if (this.tabSwitcher.active()) {
      event.preventDefault();
      event.stopPropagation();
      if (event.key === 'Escape') this.tabSwitcher.cancel();
      else if (!event.ctrlKey) this.tabSwitcher.commit();
      else if (event.key === 'Tab') this.tabSwitcher.step(event.shiftKey ? -1 : 1);
      return;
    }
    if (event.key !== 'Tab' || !this.tabSwitchAllowed(event)) return;
    if (this.tabSwitcher.step(event.shiftKey ? -1 : 1)) {
      event.preventDefault();
      event.stopPropagation();
    }
  }

  private tabSwitchAllowed(event: KeyboardEvent): boolean {
    return (
      event.ctrlKey &&
      !event.metaKey &&
      !event.altKey &&
      this.chatViewReady() &&
      !this.ui.paletteOpen() &&
      !this.ui.projectSwitcherOpen() &&
      this.dialogs.openDialogs.length === 0 &&
      this.document.querySelector('[aria-modal="true"], .cdk-overlay-backdrop-showing') === null
    );
  }

  private chatViewReady(): boolean {
    return this.activeViewId() === 'chat' && this.projectState.status() === 'ready';
  }
}

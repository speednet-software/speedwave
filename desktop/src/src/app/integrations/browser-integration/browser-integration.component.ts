import {
  ChangeDetectionStrategy,
  Component,
  DestroyRef,
  computed,
  effect,
  inject,
  input,
  signal,
  untracked,
} from '@angular/core';

import { TauriService } from '../../services/tauri.service';
import { PendingChangesService } from '../../services/pending-changes.service';
import {
  browserPairingConfirm,
  browserPairingRevoke,
  browserPairingStart,
  browserSessionEnd,
  browserSessionOpen,
  browserSessionStop,
  browserStatus,
  setIntegrationEnabled,
} from '../../services/tauri-commands.generated';
import { BrowserPairing, BrowserSession, BrowserStatus } from '../../models/browser';
import { BROWSER_SERVICE } from '../../models/integration';
import { errorText } from '../../shared/error-text';
import { BrowserSettingsComponent, type BrowserLink } from './browser-settings.component';
import { ToggleComponent } from '../../shared/toggle.component';
import { IconComponent } from '../../shared/icon.component';

const BROWSER_STATUS_POLL_MS = 2000;
const FALLBACK_MARKER = 'Browser channel in fallback mode (IPv6 unavailable).';
const ENABLED_HELP = 'The agent can use your browser with the settings below.';
const DISABLED_HELP = 'Off. The agent has no access to your browser. Your settings stay.';
const PAIR_HINT =
  'Open the Speedwave panel in your browser, then enter its code here. Load the extension from a folder outside your Speedwave projects: the agent can change files inside a project.';
const UNPACKED_WARNING =
  'The extension was loaded manually (Load unpacked). It does not update by itself: replace its folder with a new build and reload it in the browser.';

/** Browser view content: the on/off switch, pairing, sessions and the project's browser settings. */
@Component({
  selector: 'app-browser-integration',
  imports: [BrowserSettingsComponent, ToggleComponent, IconComponent],
  changeDetection: ChangeDetectionStrategy.OnPush,
  host: { class: 'block' },
  template: `
    @let current = status();
    <section class="mx-auto max-w-3xl px-6 pb-20 text-sm" data-testid="browser-integration">
      <div class="browser-enable-row" data-testid="browser-enable-row">
        <div>
          <div class="text-[12.5px] font-medium text-[var(--ink)]">
            Use the browser in this project
          </div>
          <p class="mt-0.5 text-[11.5px] text-[var(--ink-mute)]" data-testid="browser-enable-help">
            {{ enabled() ? enabledHelp : disabledHelp }}
          </p>
        </div>
        <app-toggle
          testId="browser-toggle"
          ariaLabel="Use the browser in this project"
          [checked]="enabled()"
          [disabled]="busy() || !project()"
          (changed)="onToggle($event)"
        />
      </div>
      @if (current?.running && enabled()) {
        <div class="browser-pairing" data-testid="browser-pairing-block">
          @if (current?.bridge_mode === 'ipv4_fallback') {
            <p class="text-[12px] text-[var(--amber)]" data-testid="browser-fallback">
              {{ fallbackMarker }}
            </p>
          }
          @if (current?.pairings?.length) {
            <ul class="space-y-2" data-testid="browser-pairings">
              @for (pairing of current?.pairings ?? []; track pairing.pairing_id) {
                @let session = sessionOf(pairing);
                <li data-testid="browser-pairing">
                  <div class="browser-pair-row">
                    <span
                      class="dot browser-dot"
                      [class.green]="pairing.connected"
                      data-testid="browser-pairing-dot"
                    ></span>
                    <span class="text-[var(--ink)]" data-testid="browser-pairing-name">{{
                      pairing.label
                    }}</span>
                    @if (pairing.browser !== pairing.label) {
                      <span
                        class="mono text-[11px] text-[var(--ink-mute)]"
                        data-testid="browser-pairing-browser"
                        >{{ pairing.browser }}</span
                      >
                    }
                    @if (pairedOn(pairing); as date) {
                      <span
                        class="mono text-[11px] text-[var(--ink-mute)]"
                        data-testid="browser-pairing-created"
                        >paired {{ date }}</span
                      >
                    }
                    @if (!pairing.connected) {
                      <span
                        class="mono text-[11px] text-[var(--ink-mute)]"
                        data-testid="browser-pairing-state"
                        >not connected</span
                      >
                    }
                    <span class="flex-1"></span>
                    @if (removing() === pairing.pairing_id) {
                      <span
                        class="text-[11px] text-[var(--ink-mute)]"
                        data-testid="browser-remove-confirm-text"
                        >The browser will need a new pairing code.</span
                      >
                      <button
                        type="button"
                        class="browser-btn"
                        [disabled]="busy()"
                        data-testid="browser-remove-confirm"
                        (click)="onRemovePairing(pairing)"
                      >
                        Remove
                      </button>
                      <button
                        type="button"
                        class="browser-btn browser-btn-ghost"
                        data-testid="browser-remove-cancel"
                        (click)="removing.set(null)"
                      >
                        Cancel
                      </button>
                    } @else {
                      <button
                        type="button"
                        class="browser-btn browser-btn-ghost"
                        [disabled]="busy()"
                        data-testid="browser-disconnect"
                        (click)="removing.set(pairing.pairing_id)"
                      >
                        Remove pairing
                      </button>
                    }
                    @if (pairing.connected && !session) {
                      <button
                        type="button"
                        class="browser-btn browser-btn-primary"
                        [disabled]="busy() || !project()"
                        data-testid="browser-session-start"
                        (click)="onStartSession(pairing)"
                      >
                        Start session
                      </button>
                    }
                  </div>
                  @if (!pairing.connected) {
                    <p class="browser-pair-help" data-testid="browser-pairing-offline-help">
                      Open your browser to connect.
                    </p>
                  }
                  @if (session) {
                    <div class="browser-session-row" data-testid="browser-session">
                      <span class="dot browser-dot" [class.green]="!session.stopped"></span>
                      <span class="text-[var(--ink)]">Session open in {{ session.project }}</span>
                      <span
                        class="mono text-[11px] text-[var(--ink-mute)]"
                        data-testid="browser-session-tabs"
                        >{{ session.tabs }} {{ session.tabs === 1 ? 'tab' : 'tabs' }}</span
                      >
                      @if (session.stopped) {
                        <span
                          class="mono text-[11px] text-[var(--amber)]"
                          data-testid="browser-session-stopped"
                          >Paused</span
                        >
                      }
                      @if (session.tabs === 0 && !session.stopped) {
                        <span
                          class="text-[11px] text-[var(--ink-mute)]"
                          data-testid="browser-session-hint"
                          >Add tabs in the Speedwave panel in your browser.</span
                        >
                      }
                      @if (session.acts && session.stopped) {
                        <span
                          class="text-[11px] text-[var(--ink-mute)]"
                          data-testid="browser-session-resume-hint"
                          >Resume in the Speedwave panel in your browser.</span
                        >
                      }
                      <span class="flex-1"></span>
                      @if (session.acts && !session.stopped) {
                        <button
                          type="button"
                          class="browser-btn"
                          [disabled]="busy()"
                          title="Pauses the agent in this browser. Resume it in the Speedwave panel in your browser."
                          data-testid="browser-session-stop"
                          (click)="onStopSession(session)"
                        >
                          Pause
                        </button>
                      }
                      <button
                        type="button"
                        class="browser-btn"
                        [disabled]="busy()"
                        data-testid="browser-session-end"
                        (click)="onEndSession(session)"
                      >
                        End session
                      </button>
                    </div>
                  }
                </li>
              }
            </ul>
          } @else {
            <div class="browser-pair-row" data-testid="browser-unpaired">
              <span class="dot browser-dot"></span>
              <span class="text-[var(--ink)]">No browser paired</span>
              <span class="flex-1"></span>
              @if (!current?.pairing?.pending) {
                <button
                  type="button"
                  class="browser-btn browser-btn-primary"
                  [disabled]="busy()"
                  data-testid="browser-pair"
                  (click)="onPair()"
                >
                  Pair a browser
                </button>
              }
            </div>
          }
          @if (current?.pairing?.pending) {
            <form class="flex flex-wrap items-center gap-2" (submit)="onConnect($event)">
              <input
                type="text"
                inputmode="numeric"
                maxlength="6"
                autocomplete="off"
                class="browser-input w-28"
                aria-label="Pairing code"
                placeholder="000000"
                [value]="code()"
                (input)="onCodeInput($event)"
                data-testid="browser-code"
              />
              <button
                type="submit"
                class="browser-btn browser-btn-primary"
                [disabled]="busy() || code().length !== 6"
                data-testid="browser-connect"
              >
                Connect
              </button>
              <span class="text-[11px] text-[var(--ink-mute)]">
                Enter the code the Speedwave panel in your browser shows ({{
                  current?.pairing?.expires_in_s
                }}
                s left).
              </span>
            </form>
            @if (current?.pairing?.unpacked) {
              <p class="text-[12px] text-[var(--amber)]" data-testid="browser-unpacked">
                {{ unpackedWarning }}
              </p>
            }
          }
          @if (!current?.pairings?.length || current?.pairing?.pending) {
            <p class="browser-pair-help" data-testid="browser-pair-hint">{{ pairHint }}</p>
          }
          @if (current?.pairings?.length && !current?.pairing?.pending) {
            <div>
              <button
                type="button"
                class="browser-btn browser-btn-ghost -ml-3"
                [disabled]="busy()"
                data-testid="browser-pair"
                (click)="onPair()"
              >
                <app-icon name="plus" class="h-3.5 w-3.5" />
                Pair another browser
              </button>
            </div>
          }
        </div>
      }
      @if (current?.enabled && project()) {
        <app-browser-settings [project]="project()" [link]="link()" />
      }
      @if (error()) {
        <p class="mt-3 text-[12px] text-red-300" role="alert" data-testid="browser-error">
          {{ error() }}
        </p>
      }
    </section>
  `,
})
export class BrowserIntegrationComponent {
  readonly project = input<string | null>(null);

  protected readonly status = signal<BrowserStatus | null>(null);
  protected readonly busy = signal(false);
  protected readonly error = signal('');
  protected readonly code = signal('');
  protected readonly removing = signal<string | null>(null);
  protected readonly fallbackMarker = FALLBACK_MARKER;
  protected readonly unpackedWarning = UNPACKED_WARNING;
  protected readonly enabledHelp = ENABLED_HELP;
  protected readonly disabledHelp = DISABLED_HELP;
  protected readonly pairHint = PAIR_HINT;
  protected readonly enabled = computed(() => this.status()?.enabled ?? false);
  protected readonly link = computed<BrowserLink>(() => {
    const pairings = this.status()?.pairings ?? [];
    if (pairings.length === 0) return 'unpaired';
    return pairings.some((p) => p.connected) ? 'connected' : 'offline';
  });

  private readonly tauri = inject(TauriService);
  private readonly pendingChanges = inject(PendingChangesService);

  constructor() {
    effect(() => {
      this.project();
      untracked(() => {
        this.error.set('');
        this.code.set('');
        void this.refresh();
      });
    });
    const timer = setInterval(() => void this.refresh(), BROWSER_STATUS_POLL_MS);
    inject(DestroyRef).onDestroy(() => clearInterval(timer));
  }

  protected async onToggle(event?: Event): Promise<void> {
    const project = this.project();
    if (!project) return;
    const enabled = !this.enabled();
    await this.run(async () => {
      await setIntegrationEnabled(this.tauri, { project, service: BROWSER_SERVICE, enabled });
      void this.pendingChanges.refresh(project);
      await this.refresh();
    });
    if (event?.target instanceof HTMLInputElement) event.target.checked = this.enabled();
  }

  protected async onPair(): Promise<void> {
    this.code.set('');
    await this.run(async () => {
      this.apply(await browserPairingStart<BrowserStatus>(this.tauri));
    });
  }

  protected onCodeInput(event: Event): void {
    this.code.set((event.target as HTMLInputElement).value.replace(/\D/g, '').slice(0, 6));
  }

  protected async onConnect(event: Event): Promise<void> {
    event.preventDefault();
    const code = this.code();
    this.code.set('');
    await this.run(async () => {
      this.apply(await browserPairingConfirm<BrowserStatus>(this.tauri, { code }));
    });
    if (this.error()) await this.refresh();
  }

  protected async onRemovePairing(pairing: BrowserPairing): Promise<void> {
    this.removing.set(null);
    await this.run(async () => {
      this.apply(
        await browserPairingRevoke<BrowserStatus>(this.tauri, { pairingId: pairing.pairing_id })
      );
    });
  }

  protected pairedOn(pairing: BrowserPairing): string {
    const created = new Date(pairing.created);
    if (Number.isNaN(created.getTime())) return '';
    return created.toLocaleDateString('en-GB', { day: 'numeric', month: 'short' });
  }

  protected sessionOf(pairing: BrowserPairing): BrowserSession | undefined {
    return this.status()?.sessions.find((s) => s.pairing_id === pairing.pairing_id);
  }

  protected async onStartSession(pairing: BrowserPairing): Promise<void> {
    await this.run(async () => {
      this.apply(
        await browserSessionOpen<BrowserStatus>(this.tauri, { pairingId: pairing.pairing_id })
      );
    });
  }

  protected async onStopSession(session: BrowserSession): Promise<void> {
    await this.run(async () => {
      this.apply(
        await browserSessionStop<BrowserStatus>(this.tauri, { pairingId: session.pairing_id })
      );
    });
  }

  protected async onEndSession(session: BrowserSession): Promise<void> {
    await this.run(async () => {
      this.apply(
        await browserSessionEnd<BrowserStatus>(this.tauri, { pairingId: session.pairing_id })
      );
    });
  }

  private async run(action: () => Promise<void>): Promise<void> {
    this.busy.set(true);
    this.error.set('');
    try {
      await action();
    } catch (e: unknown) {
      this.error.set(errorText(e));
    } finally {
      this.busy.set(false);
    }
  }

  private async refresh(): Promise<void> {
    try {
      this.apply(await browserStatus<BrowserStatus>(this.tauri));
    } catch (e: unknown) {
      this.error.set(errorText(e));
    }
  }

  private apply(next: BrowserStatus | null | undefined): void {
    if (next) this.status.set(next);
  }
}

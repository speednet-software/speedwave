import {
  ChangeDetectionStrategy,
  Component,
  DestroyRef,
  effect,
  inject,
  input,
  signal,
  untracked,
} from '@angular/core';

import { TauriService } from '../../services/tauri.service';
import { ProjectStateService } from '../../services/project-state.service';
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
import { BrowserSettingsComponent } from './browser-settings.component';

const BROWSER_STATUS_POLL_MS = 2000;
const FALLBACK_MARKER = 'Browser channel in fallback mode (IPv6 unavailable).';
const UNPACKED_WARNING =
  'The extension was loaded manually (Load unpacked). It does not update by itself: replace its folder with a new build and reload it in the browser.';

/** Browser view content: header controls, pairing, sessions and the project's browser settings. */
@Component({
  selector: 'app-browser-integration',
  imports: [BrowserSettingsComponent],
  changeDetection: ChangeDetectionStrategy.OnPush,
  host: {
    class: 'flex h-full min-w-0 flex-1 flex-col overflow-hidden bg-[var(--bg)] text-[var(--ink)]',
  },
  template: `
    <header
      class="flex flex-wrap items-start justify-between gap-x-6 gap-y-3 border-b border-[var(--line)] px-6 pb-3.5 pt-4"
      data-testid="browser-header"
    >
      <div class="min-w-0">
        <ng-content select="[browserHeading]" />
      </div>
      <div class="flex flex-shrink-0 items-center gap-3">
        <ng-content select="[browserProject]" />
        <span
          class="mono inline-flex items-center gap-1.5 text-[11px] text-[var(--ink-mute)]"
          data-testid="browser-connection"
        >
          <span class="dot browser-dot" [class.green]="status()?.connected ?? false"></span>
          {{ connectionText() }}
        </span>
        <button
          type="button"
          class="toggle"
          [class.on]="status()?.enabled ?? false"
          [attr.aria-pressed]="status()?.enabled ?? false"
          [attr.aria-label]="(status()?.enabled ? 'Disable' : 'Enable') + ' browser'"
          [disabled]="busy() || !project()"
          data-testid="browser-toggle"
          (click)="onToggle()"
        ></button>
      </div>
    </header>
    <section class="flex-1 overflow-y-auto" data-testid="browser-integration">
      <div class="mx-auto max-w-3xl space-y-4 px-6 py-4">
        @let current = status();
        @if (current && !current.enabled) {
          <div class="py-6 text-sm" data-testid="browser-off">
            <h2 class="text-[15px] font-semibold text-[var(--ink)]">
              Browser is off in this project
            </h2>
            <p class="mt-1 text-[13px] text-[var(--ink-dim)]">
              Turn it on, then pair Chrome with a code. Your saved settings stay.
            </p>
            <button
              type="button"
              class="mono mt-3 shrink-0 whitespace-nowrap rounded bg-[var(--accent)] px-4 py-1.5 text-[11px] font-medium text-[var(--on-accent)] hover:opacity-90 disabled:cursor-not-allowed disabled:opacity-40"
              [disabled]="busy() || !project()"
              data-testid="browser-turn-on"
              (click)="onToggle()"
            >
              Turn on
            </button>
          </div>
        }
        @if (current?.running) {
          <div class="space-y-3 text-sm" data-testid="browser-pairing-block">
            @if (current?.bridge_mode === 'ipv4_fallback') {
              <p class="text-[12px] text-[var(--amber)]" data-testid="browser-fallback">
                {{ fallbackMarker }}
              </p>
            }
            @if (current?.pairings?.length) {
              <ul class="divide-y divide-[var(--line)]" data-testid="browser-pairings">
                @for (pairing of current?.pairings ?? []; track pairing.pairing_id) {
                  <li class="py-1.5" data-testid="browser-pairing">
                    <div class="flex flex-wrap items-center gap-2.5">
                      <span
                        class="dot browser-dot"
                        [class.green]="pairing.connected"
                        data-testid="browser-pairing-dot"
                      ></span>
                      <span class="text-[var(--ink)]">{{ pairing.label }}</span>
                      <span class="mono text-[11px] text-[var(--ink-mute)]">{{
                        pairing.browser
                      }}</span>
                      @if (pairedOn(pairing); as date) {
                        <span
                          class="mono text-[11px] text-[var(--ink-mute)]"
                          data-testid="browser-pairing-created"
                          >paired {{ date }}</span
                        >
                      }
                      <span
                        class="mono text-[11px] text-[var(--ink-mute)]"
                        data-testid="browser-pairing-state"
                        >{{ pairing.connected ? 'Connected' : 'Not connected' }}</span
                      >
                      @let session = sessionOf(pairing);
                      @if (pairing.connected && !session) {
                        <button
                          type="button"
                          class="ml-auto mono shrink-0 whitespace-nowrap rounded bg-[var(--accent)] px-4 py-1.5 text-[11px] font-medium text-[var(--on-accent)] hover:opacity-90 disabled:cursor-not-allowed disabled:opacity-40"
                          [disabled]="busy() || !project()"
                          data-testid="browser-session-start"
                          (click)="onStartSession(pairing)"
                        >
                          Start session
                        </button>
                      }
                      @if (removing() === pairing.pairing_id) {
                        <span
                          class="text-[11px] text-[var(--ink-mute)]"
                          [class.ml-auto]="!pairing.connected || session"
                          data-testid="browser-remove-confirm-text"
                          >The browser will need a new pairing code.</span
                        >
                        <button
                          type="button"
                          class="mono shrink-0 whitespace-nowrap rounded bg-[var(--accent)] px-4 py-1.5 text-[11px] font-medium text-[var(--on-accent)] hover:opacity-90 disabled:cursor-not-allowed disabled:opacity-40"
                          [disabled]="busy()"
                          data-testid="browser-remove-confirm"
                          (click)="onRemovePairing(pairing)"
                        >
                          Remove
                        </button>
                        <button
                          type="button"
                          class="btn-outline-accent shrink-0 whitespace-nowrap px-3 py-1 text-[11px]"
                          data-testid="browser-remove-cancel"
                          (click)="removing.set(null)"
                        >
                          Cancel
                        </button>
                      } @else {
                        <button
                          type="button"
                          class="btn-outline-accent shrink-0 whitespace-nowrap px-3 py-1 text-[11px]"
                          [class.ml-auto]="!pairing.connected || session"
                          [disabled]="busy()"
                          data-testid="browser-disconnect"
                          (click)="removing.set(pairing.pairing_id)"
                        >
                          Remove pairing
                        </button>
                      }
                    </div>
                    @if (session) {
                      <div
                        class="mt-2 flex flex-wrap items-center gap-2.5 rounded border border-[var(--line)] bg-[var(--bg)] px-2.5 py-2 text-[12px]"
                        data-testid="browser-session"
                      >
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
                            >Add tabs in the Speedwave panel in Chrome.</span
                          >
                        }
                        @if (session.acts && !session.stopped) {
                          <button
                            type="button"
                            class="ml-auto btn-outline-accent shrink-0 whitespace-nowrap px-3 py-1 text-[11px]"
                            [disabled]="busy()"
                            title="Pauses the agent in this browser. Resume it in the Speedwave panel in Chrome."
                            data-testid="browser-session-stop"
                            (click)="onStopSession(session)"
                          >
                            Pause
                          </button>
                        }
                        @if (session.acts && session.stopped) {
                          <span
                            class="text-[11px] text-[var(--ink-mute)]"
                            data-testid="browser-session-resume-hint"
                            >Resume in the Speedwave panel in Chrome.</span
                          >
                        }
                        <button
                          type="button"
                          class="btn-outline-accent shrink-0 whitespace-nowrap px-3 py-1 text-[11px]"
                          [class.ml-auto]="!session.acts || session.stopped"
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
            }
            @if (current?.pairing?.pending) {
              <form class="flex items-center gap-2" (submit)="onConnect($event)">
                <input
                  type="text"
                  inputmode="numeric"
                  maxlength="6"
                  autocomplete="off"
                  class="mono w-28 rounded border border-[var(--line)] bg-[var(--bg)] px-2 py-1"
                  aria-label="Pairing code"
                  placeholder="000000"
                  [value]="code()"
                  (input)="onCodeInput($event)"
                  data-testid="browser-code"
                />
                <button
                  type="submit"
                  class="mono shrink-0 whitespace-nowrap rounded bg-[var(--accent)] px-4 py-1.5 text-[11px] font-medium text-[var(--on-accent)] hover:opacity-90 disabled:cursor-not-allowed disabled:opacity-40"
                  [disabled]="busy() || code().length !== 6"
                  data-testid="browser-connect"
                >
                  Connect
                </button>
                <span class="text-[11px] text-[var(--ink-mute)]">
                  Enter the code the Speedwave panel in Chrome shows ({{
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
            } @else {
              <div class="flex items-center gap-3">
                <button
                  type="button"
                  class="mono shrink-0 whitespace-nowrap rounded bg-[var(--accent)] px-4 py-1.5 text-[11px] font-medium text-[var(--on-accent)] hover:opacity-90 disabled:cursor-not-allowed disabled:opacity-40"
                  [disabled]="busy()"
                  data-testid="browser-pair"
                  (click)="onPair()"
                >
                  {{ current?.pairings?.length ? 'Pair another browser' : 'Pair a browser' }}
                </button>
                <span class="text-[11px] text-[var(--ink-mute)]" data-testid="browser-pair-hint">
                  Load the Speedwave extension from a folder outside your Speedwave projects: the
                  agent can change files inside a project.
                </span>
              </div>
            }
          </div>
        }
        @if (current?.enabled && project()) {
          <app-browser-settings [project]="project()" />
        }
        @if (error()) {
          <p class="text-[12px] text-red-300" role="alert" data-testid="browser-error">
            {{ error() }}
          </p>
        }
      </div>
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

  private readonly tauri = inject(TauriService);
  private readonly projectState = inject(ProjectStateService);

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

  protected connectionText(): string {
    const current = this.status();
    if (!current?.running) return 'Off';
    const session = current.sessions.find((s) => s.project === this.project());
    if (session) return `Connected, ${session.tabs} tab(s) shared`;
    return current.connected ? 'Connected' : 'Waiting for Chrome';
  }

  protected async onToggle(): Promise<void> {
    const project = this.project();
    if (!project) return;
    const enabled = !(this.status()?.enabled ?? false);
    await this.run(async () => {
      await setIntegrationEnabled(this.tauri, { project, service: BROWSER_SERVICE, enabled });
      this.projectState.requestRestartFor(project);
      await this.refresh();
    });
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

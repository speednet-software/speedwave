import {
  ChangeDetectionStrategy,
  Component,
  computed,
  effect,
  inject,
  input,
  signal,
  untracked,
} from '@angular/core';
import { CommonModule } from '@angular/common';
import { PluginBridgeService } from '../../services/plugin-bridge.service';
import { LoggerService } from '../../services/logger.service';
import type { PluginBridgeCredentials } from '../../models/plugin';

type BridgeUiState = 'error' | 'connected' | 'companion' | 'waiting';

const BRIDGE_UI: Record<BridgeUiState, { color: string; label: string }> = {
  error: { color: 'var(--red)', label: 'Error: could not open a port' },
  connected: { color: 'var(--green)', label: 'connected' },
  companion: { color: 'var(--accent)', label: 'companion connected, waiting for worker call' },
  waiting: { color: 'var(--ink-mute)', label: 'waiting for connection' },
};

/** Bridge connection card for any plugin whose manifest declares host_bridge. */
@Component({
  selector: 'app-bridge-connection',
  imports: [CommonModule],
  changeDetection: ChangeDetectionStrategy.OnPush,
  template: `
    <section
      class="mt-6 rounded border border-[var(--line)] bg-[var(--bg-1)] p-4"
      data-testid="bridge-connection"
    >
      <div
        class="mono mb-3 flex items-center gap-2 text-[10px] uppercase tracking-widest text-[var(--ink-mute)]"
      >
        Bridge connection
        <span class="dot" [style.background]="dotColor()" data-testid="bridge-status-dot"></span>
        <span data-testid="bridge-status-label">{{ statusLabel() }}</span>
      </div>

      @if (portError(); as portErr) {
        <p class="mono mb-2 text-[12px] text-red-300" data-testid="bridge-port-error">
          {{ portErr }}
        </p>
      } @else if (error()) {
        <p class="mono mb-2 text-[12px] text-red-300" data-testid="bridge-error">
          {{ error() }}
        </p>
      } @else {
        <p class="mb-2 text-[12px] leading-relaxed text-[var(--ink-dim)]">
          Paste these into your companion app (e.g. a design-tool desktop app). The worker container
          uses an internal address; this URL is for external clients on the same host.
        </p>

        <label
          for="bridge-url-input"
          class="mono mb-1 block text-[10px] uppercase tracking-widest text-[var(--ink-mute)]"
        >
          Address
        </label>
        <div class="mb-3 flex items-center gap-2">
          <input
            id="bridge-url-input"
            readonly
            class="mono flex-1 rounded border border-[var(--line)] bg-[var(--bg-2)] px-2 py-1 text-[12px] text-[var(--ink)]"
            [value]="url() ?? ''"
            data-testid="bridge-url-input"
          />
          <button
            type="button"
            class="mono rounded border border-[var(--line)] bg-[var(--bg-2)] px-3 py-1 text-[11px] text-[var(--ink-mute)] hover:text-[var(--ink)]"
            data-testid="bridge-url-copy"
            (click)="copy('url')"
          >
            {{ copiedField() === 'url' ? 'Copied' : 'Copy' }}
          </button>
        </div>
        <p class="mb-1 text-[11.5px] text-[var(--ink-mute)]" data-testid="bridge-port-note">
          Port assigned when the project starts; it changes after a restart.
        </p>
        <p class="mb-3 text-[11.5px] text-[var(--ink-mute)]" data-testid="bridge-repaste-note">
          Paste this address into {{ displayName() }} again after Speedwave restarts.
        </p>

        <label
          for="bridge-token-input"
          class="mono mb-1 block text-[10px] uppercase tracking-widest text-[var(--ink-mute)]"
        >
          Token
        </label>
        <div class="flex items-center gap-2">
          <input
            id="bridge-token-input"
            readonly
            class="mono flex-1 rounded border border-[var(--line)] bg-[var(--bg-2)] px-2 py-1 text-[12px] text-[var(--ink)]"
            [type]="tokenRevealed() ? 'text' : 'password'"
            [value]="token() ?? ''"
            data-testid="bridge-token-input"
          />
          <button
            type="button"
            class="mono rounded border border-[var(--line)] bg-[var(--bg-2)] px-3 py-1 text-[11px] text-[var(--ink-mute)] hover:text-[var(--ink)]"
            data-testid="bridge-token-reveal"
            (click)="toggleReveal()"
          >
            {{ tokenRevealed() ? 'hide' : 'reveal' }}
          </button>
          <button
            type="button"
            class="mono rounded border border-[var(--line)] bg-[var(--bg-2)] px-3 py-1 text-[11px] text-[var(--ink-mute)] hover:text-[var(--ink)]"
            data-testid="bridge-token-copy"
            (click)="copy('token')"
          >
            {{ copiedField() === 'token' ? 'Copied' : 'Copy' }}
          </button>
        </div>
        @if (copyError()) {
          <p class="mono mt-2 text-[11px] text-red-300" data-testid="bridge-copy-error">
            {{ copyError() }}
          </p>
        }
      }
    </section>
  `,
})
export class BridgeConnectionComponent {
  readonly project = input.required<string>();
  readonly slug = input.required<string>();

  private readonly bridgeService = inject(PluginBridgeService);
  private readonly log = inject(LoggerService);

  readonly url = signal<string | null>(null);
  readonly token = signal<string | null>(null);
  readonly tokenRevealed = signal(false);
  readonly copiedField = signal<'url' | 'token' | null>(null);
  readonly error = signal<string | null>(null);
  readonly copyError = signal<string | null>(null);

  readonly status = computed(() => this.bridgeService.status(this.project(), this.slug())());

  readonly portError = computed(() => {
    const s = this.status();
    return s && !s.running && s.error ? s.error : null;
  });

  readonly displayName = computed(() => {
    const s = this.status();
    return s?.running ? s.display_name : this.slug();
  });

  readonly uiState = computed<BridgeUiState>(() => {
    const s = this.status();
    let state: BridgeUiState = 'waiting';
    if (s && !s.running && s.error) state = 'error';
    else if (s?.running && s.paired) state = 'connected';
    else if (s?.running && s.partner_connected) state = 'companion';
    return state;
  });

  readonly dotColor = computed(() => BRIDGE_UI[this.uiState()].color);

  readonly statusLabel = computed(() => BRIDGE_UI[this.uiState()].label);

  /** Loads the address and token whenever the project or the plugin changes. */
  constructor() {
    effect(() => {
      const project = this.project();
      const slug = this.slug();
      untracked(() => void this.load(project, slug));
    });
  }

  /**
   * Copies the bridge URL or token to the clipboard and flashes "copied".
   * @param field - Which field to copy.
   */
  async copy(field: 'url' | 'token'): Promise<void> {
    const value = field === 'url' ? this.url() : this.token();
    if (!value) return;
    try {
      await navigator.clipboard.writeText(value);
      this.copiedField.set(field);
      setTimeout(() => {
        if (this.copiedField() === field) this.copiedField.set(null);
      }, 1500);
    } catch (err) {
      this.log.warn(`BridgeConnectionComponent: clipboard write failed: ${String(err)}`);
      this.copyError.set('Could not copy to clipboard');
      setTimeout(() => {
        if (this.copyError() === 'Could not copy to clipboard') this.copyError.set(null);
      }, 3000);
    }
  }

  /** Toggles between masked password and revealed plaintext for the bridge token. */
  toggleReveal(): void {
    this.tokenRevealed.update((v) => !v);
  }

  private async load(project: string, slug: string): Promise<void> {
    this.url.set(null);
    this.token.set(null);
    this.error.set(null);
    try {
      await this.bridgeService.refresh(project, slug);
      const creds = this.portError() ? null : await this.bridgeService.credentials(project, slug);
      if (this.isCurrent(project, slug)) this.show(creds);
    } catch (err) {
      this.log.error(`BridgeConnectionComponent: load failed: ${String(err)}`);
      if (this.isCurrent(project, slug)) this.error.set(`Bridge unavailable: ${messageOf(err)}`);
    }
  }

  private isCurrent(project: string, slug: string): boolean {
    return this.project() === project && this.slug() === slug;
  }

  private show(creds: PluginBridgeCredentials | null): void {
    this.url.set(creds?.url ?? null);
    this.token.set(creds?.token ?? null);
  }
}

/**
 * Message text of a thrown value.
 * @param err - The thrown value.
 */
function messageOf(err: unknown): string {
  return err instanceof Error ? err.message : String(err);
}

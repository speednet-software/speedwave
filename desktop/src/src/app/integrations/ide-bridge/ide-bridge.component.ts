import {
  ChangeDetectionStrategy,
  Component,
  OnDestroy,
  OnInit,
  computed,
  effect,
  inject,
  input,
  signal,
  untracked,
} from '@angular/core';
import { TauriService } from '../../services/tauri.service';
import {
  disconnectIde,
  getSelectedIde,
  listAvailableIdes,
  selectIde,
} from '../../services/tauri-commands.generated';
import { LoggerService } from '../../services/logger.service';
import { HarnessService } from '../../services/harness.service';
import { HealthStoreService } from '../../services/health-store.service';
import { SystemHealthService } from '../../services/system-health.service';
import { ModalOverlayComponent } from '../../shell/modal-overlay/modal-overlay.component';
import { DetectedIde } from '../../models/health';

interface ChosenIde {
  ide_name: string;
  port: number;
}

interface IdeBridgeEvent {
  project: string;
  kind: string;
  detail: string;
}

const POLL_INTERVAL_MS = 5000;
const EVENT_VISIBLE_MS = 9000;
const EVENT_FADE_MS = 1000;

/** Manages the IDE window of one project: detection, selection and bridge state. */
@Component({
  selector: 'app-ide-bridge',
  imports: [ModalOverlayComponent],
  changeDetection: ChangeDetectionStrategy.OnPush,
  template: `
    <section id="ide-bridge" class="mb-6" data-testid="integrations-ide-bridge">
      <h2 class="view-title view-title-section text-[var(--ink)]">IDE</h2>

      <div class="mt-3 flex flex-wrap items-center gap-3" data-testid="ide-status">
        <span class="pill" [class]="stateTone()" data-testid="ide-state">{{ stateLabel() }}</span>
        @if (bridgePort() !== null) {
          <span class="mono text-[12px] text-[var(--ink-dim)]" data-testid="ide-bridge-port"
            >Bridge port: {{ bridgePort() }} (assigned at project start)</span
          >
        }
      </div>

      @if (lastEvent()) {
        <div
          class="mono mt-3 rounded border border-[var(--line)] bg-[var(--bg-1)] px-3 py-1.5 text-[11px] text-[var(--ink-mute)] transition-opacity duration-1000 ease-out"
          [class.opacity-0]="eventFading()"
          data-testid="event-banner"
        >
          {{ lastEvent() }}
        </div>
      }

      <div class="mt-3 overflow-hidden rounded border border-[var(--line)]">
        <table class="mono w-full border-collapse text-[12.5px]">
          <thead>
            <tr
              class="bg-[var(--bg-1)] text-[10px] uppercase tracking-widest text-[var(--ink-mute)]"
            >
              <th class="px-3 py-2 text-left font-medium">detected IDE windows</th>
              <th class="px-3 py-2 text-left font-medium">port</th>
              <th class="px-3 py-2 text-right font-medium">status</th>
            </tr>
          </thead>
          <tbody class="divide-y divide-[var(--line)]">
            @if (availableIdes().length === 0) {
              <tr>
                <td colspan="3" class="px-3 py-3 text-[var(--ink-mute)]" data-testid="no-data">
                  No IDE detected. Open Cursor or VS Code with the {{ harness.name() }} extension.
                </td>
              </tr>
            } @else {
              @for (ide of availableIdes(); track ide.ide_name + ':' + ide.port) {
                <tr data-testid="ide-row">
                  <td class="px-3 py-2">
                    <span class="text-[var(--ink)]" data-testid="ide-row-name">{{
                      ide.ide_name
                    }}</span>
                    @if (ide.workspace_folders.length > 0) {
                      <span class="ml-2 text-[var(--ink-mute)]">{{
                        ide.workspace_folders.join(', ')
                      }}</span>
                    }
                    @if (ide.suggested) {
                      <span class="ml-2 text-[var(--accent)]" data-testid="ide-row-suggested"
                        >(suggested, same folder as project)</span
                      >
                    }
                    @if (ide.used_by) {
                      <span class="ml-2 text-[var(--amber)]" data-testid="ide-row-used-by"
                        >used by {{ ide.used_by }}</span
                      >
                    }
                  </td>
                  <td class="px-3 py-2 text-[var(--ink-dim)]">
                    @if (ide.port !== null) {
                      :{{ ide.port }}
                    } @else {
                      -
                    }
                  </td>
                  <td class="px-3 py-2 text-right">
                    @if (isSelected(ide)) {
                      <button
                        type="button"
                        class="pill green hover:bg-red-500/20 disabled:opacity-40 disabled:cursor-not-allowed"
                        [disabled]="ideConnecting()"
                        (click)="disconnectIde()"
                        data-testid="disconnect-btn"
                        data-active="true"
                        title="Click to disconnect"
                      >
                        connected ✕
                      </button>
                    } @else {
                      <button
                        type="button"
                        class="pill accent hover:bg-[var(--accent-soft)] disabled:opacity-40 disabled:cursor-not-allowed"
                        [disabled]="ideConnecting()"
                        (click)="choose(ide)"
                        data-testid="connect-btn"
                      >
                        connect →
                      </button>
                    }
                  </td>
                </tr>
              }
            }
          </tbody>
        </table>
      </div>

      <p class="mt-3 text-[12px] text-[var(--ink-mute)]">
        Each project has its own IDE bridge. Tabs of this project see only this IDE.
      </p>

      @if (ideError()) {
        <div
          class="mono mt-3 rounded border border-red-500/40 bg-red-500/5 px-3 py-2 text-[11px] text-red-300"
          data-testid="error-banner"
        >
          {{ ideError() }}
        </div>
      }
    </section>

    <app-modal-overlay
      [open]="pendingMove() !== null"
      kicker="move IDE window"
      kickerColor="amber"
      modalTitle="Move IDE window"
      [body]="moveQuestion()"
      primaryLabel="Move"
      secondaryLabel="Cancel"
      testId="ide-move-confirm"
      primaryTestId="ide-move-ok"
      secondaryTestId="ide-move-cancel"
      (primary)="confirmMove()"
      (secondary)="cancelMove()"
      (closed)="cancelMove()"
    />
  `,
})
export class IdeBridgeComponent implements OnInit, OnDestroy {
  readonly project = input.required<string>();

  protected readonly availableIdes = signal<DetectedIde[]>([]);
  protected readonly ideConnecting = signal(false);
  protected readonly ideError = signal<string | null>(null);
  protected readonly lastEvent = signal<string | null>(null);
  protected readonly eventFading = signal(false);
  protected readonly pendingMove = signal<DetectedIde | null>(null);

  protected readonly harness = inject(HarnessService);

  private readonly selectedIde = signal<ChosenIde | null>(null);
  private readonly tauri = inject(TauriService);
  private readonly log = inject(LoggerService);
  private readonly health = inject(HealthStoreService).health;
  private readonly systemHealth = inject(SystemHealthService);
  private ideIntervalId: ReturnType<typeof setInterval> | null = null;
  private eventTimerId: ReturnType<typeof setTimeout> | null = null;
  private unlistenEvent: (() => void) | null = null;

  protected readonly bridgePort = computed(() => this.ideBridgeRow()?.port ?? null);

  protected readonly stateLabel = computed(() => {
    const selected = this.selectedIde();
    const connected = this.ideBridgeRow()?.state === 'connected';
    let label = 'Not connected';
    if (selected) label = connected ? `Connected: ${selected.ide_name}` : 'Waiting for IDE';
    return label;
  });

  protected readonly stateTone = computed(() => {
    const label = this.stateLabel();
    let tone = '';
    if (label.startsWith('Connected')) tone = 'green';
    else if (label === 'Waiting for IDE') tone = 'amber';
    return tone;
  });

  protected readonly moveQuestion = computed(() => {
    const other = this.pendingMove()?.used_by;
    return other
      ? `Move this IDE window from ${other} to ${this.project()}? Tabs of ${other} lose the IDE connection.`
      : '';
  });

  constructor() {
    effect(() => {
      const project = this.project();
      untracked(() => {
        this.selectedIde.set(null);
        this.availableIdes.set([]);
        this.pendingMove.set(null);
        void this.loadSelectedIde(project);
        void this.pollIdes();
        void this.systemHealth.refresh();
      });
    });
  }

  /** Starts polling and listening. */
  ngOnInit(): void {
    void this.systemHealth.ensurePolling();
    this.ideIntervalId = setInterval(() => void this.pollIdes(), POLL_INTERVAL_MS);

    this.tauri
      .listen<IdeBridgeEvent>('ide_bridge_event', (event) => this.onBridgeEvent(event.payload))
      .then((unlisten) => {
        this.unlistenEvent = unlisten;
      })
      .catch(() => {});
  }

  /** Stops polling and listening. */
  ngOnDestroy(): void {
    if (this.ideIntervalId !== null) {
      clearInterval(this.ideIntervalId);
      this.ideIntervalId = null;
    }
    if (this.eventTimerId !== null) {
      clearTimeout(this.eventTimerId);
      this.eventTimerId = null;
    }
    if (this.unlistenEvent) {
      this.unlistenEvent();
      this.unlistenEvent = null;
    }
  }

  protected isSelected(ide: DetectedIde): boolean {
    const selected = this.selectedIde();
    return !!selected && selected.ide_name === ide.ide_name && selected.port === ide.port;
  }

  protected choose(ide: DetectedIde): void {
    if (ide.used_by) {
      this.pendingMove.set(ide);
    } else {
      void this.connectIde(ide, false);
    }
  }

  protected confirmMove(): void {
    const ide = this.pendingMove();
    this.pendingMove.set(null);
    if (ide) void this.connectIde(ide, true);
  }

  protected cancelMove(): void {
    this.pendingMove.set(null);
  }

  protected async disconnectIde(): Promise<void> {
    const project = this.project();
    this.ideConnecting.set(true);
    this.ideError.set(null);
    try {
      await disconnectIde(this.tauri, { project });
      this.selectedIde.set(null);
      void this.systemHealth.refresh();
    } catch (err) {
      this.ideError.set(`Failed to disconnect: ${err}`);
    } finally {
      this.ideConnecting.set(false);
    }
  }

  private ideBridgeRow() {
    const project = this.project();
    return this.health()?.bridges.find((b) => b.project === project && b.bridge === 'ide');
  }

  private async connectIde(ide: DetectedIde, takeOver: boolean): Promise<void> {
    if (ide.port === null) {
      this.ideError.set(`${ide.ide_name} has no port, cannot connect`);
    } else {
      this.ideConnecting.set(true);
      this.ideError.set(null);
      try {
        await selectIde(this.tauri, {
          project: this.project(),
          ideName: ide.ide_name,
          port: ide.port,
          takeOver,
        });
        this.selectedIde.set({ ide_name: ide.ide_name, port: ide.port });
        void this.pollIdes();
        void this.systemHealth.refresh();
      } catch (err) {
        this.ideError.set(`Failed to connect to ${ide.ide_name}: ${err}`);
      } finally {
        this.ideConnecting.set(false);
      }
    }
  }

  private onBridgeEvent(event: IdeBridgeEvent): void {
    if (event.project !== this.project()) return;
    this.lastEvent.set(`${event.kind}: ${event.detail}`);
    this.eventFading.set(false);
    if (this.eventTimerId !== null) clearTimeout(this.eventTimerId);
    this.eventTimerId = setTimeout(() => {
      this.eventFading.set(true);
      this.eventTimerId = setTimeout(() => {
        this.lastEvent.set(null);
        this.eventFading.set(false);
        this.eventTimerId = null;
      }, EVENT_FADE_MS);
    }, EVENT_VISIBLE_MS);
    void this.systemHealth.refresh();
  }

  private async loadSelectedIde(project: string): Promise<void> {
    try {
      const sel = await getSelectedIde<ChosenIde | null>(this.tauri, { project });
      if (project === this.project()) {
        this.selectedIde.set(sel ? { ide_name: sel.ide_name, port: sel.port } : null);
      }
    } catch (e: unknown) {
      if (this.tauri.isRunningInTauri()) {
        this.log.warn(`loadSelectedIde failed: ${String(e)}`);
      }
    }
  }

  private async pollIdes(): Promise<void> {
    const project = this.project();
    try {
      const ides = await listAvailableIdes<DetectedIde[]>(this.tauri, { project });
      if (project === this.project()) this.availableIdes.set(ides);
    } catch (e: unknown) {
      if (this.tauri.isRunningInTauri()) {
        this.log.warn(`pollIdes failed: ${String(e)}`);
      }
    }
  }
}

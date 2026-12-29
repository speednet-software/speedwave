import { ChangeDetectionStrategy, Component, computed, inject, signal } from '@angular/core';
import { TauriService } from '../services/tauri.service';
import { exportDiagnostics } from '../services/tauri-commands.generated';
import { SystemHealthService } from '../services/system-health.service';
import { ProjectFilterComponent } from '../project-switcher/project-filter.component';
import { ModalOverlayComponent } from '../shell/modal-overlay/modal-overlay.component';
import { RecreateOnDirective } from '../shared/recreate-on.directive';
import { TooltipDirective } from '../shared/tooltip.directive';
import { HealthViewComponent } from './health-view.component';
import { LogsViewComponent } from '../logs-view/logs-view.component';
import { attentionCount } from './health-summary';

type SystemTab = 'health' | 'logs';

const TABS: readonly { id: SystemTab; label: string }[] = [
  { id: 'health', label: 'Health' },
  { id: 'logs', label: 'Logs' },
];

type ExportWindow = '2h' | '24h' | '7d' | '30d';

const EXPORT_WINDOWS: readonly { value: ExportWindow; label: string }[] = [
  { value: '2h', label: '2 h' },
  { value: '24h', label: '24 h' },
  { value: '7d', label: '7 days' },
  { value: '30d', label: '30 days' },
];

const DEFAULT_EXPORT_WINDOW: ExportWindow = '7d';

const KEY_TARGETS = new Map<string, (index: number, count: number) => number>([
  ['ArrowRight', (index, count) => (index + 1) % count],
  ['ArrowLeft', (index, count) => (index - 1 + count) % count],
  ['Home', () => 0],
  ['End', (_index, count) => count - 1],
]);

/** System screen: Health and Logs tabs under one header that also exports the diagnostics. */
@Component({
  selector: 'app-system',
  imports: [
    HealthViewComponent,
    LogsViewComponent,
    ModalOverlayComponent,
    ProjectFilterComponent,
    RecreateOnDirective,
    TooltipDirective,
  ],
  changeDetection: ChangeDetectionStrategy.OnPush,
  template: `
    <div
      class="flex h-11 flex-shrink-0 items-stretch gap-5 border-b border-[var(--line)] bg-[var(--bg-1)] px-4 md:px-6"
      data-testid="logs-header"
    >
      <h1
        class="view-title view-title-page flex items-center truncate text-[var(--ink)]"
        data-testid="logs-title"
      >
        System
      </h1>
      <div class="flex gap-1" role="tablist" aria-label="System">
        @for (t of tabs; track t.id) {
          <button
            type="button"
            role="tab"
            class="-mb-px flex items-center gap-1.5 border-b-2 px-2.5 text-[13px] font-medium"
            [style.borderBottomColor]="tab() === t.id ? 'var(--accent)' : 'transparent'"
            [style.color]="tab() === t.id ? 'var(--ink)' : 'var(--ink-mute)'"
            [id]="'system-tab-' + t.id"
            [attr.aria-selected]="tab() === t.id"
            [attr.aria-controls]="'system-panel-' + t.id"
            [attr.tabindex]="tab() === t.id ? 0 : -1"
            [attr.data-testid]="'system-tab-' + t.id"
            (click)="select(t.id)"
            (keydown)="onTabKeydown($event)"
          >
            {{ t.label }}
            @if (t.id === 'health' && attention() > 0) {
              <span
                class="mono rounded border border-[var(--amber)] px-1.5 py-0.5 text-[10.5px] leading-none text-[var(--amber)]"
                data-testid="system-tab-count"
                [attr.aria-label]="attention() + ' need attention'"
                >{{ attention() }}</span
              >
            }
          </button>
        }
      </div>
      <div class="ml-auto flex flex-shrink-0 items-center gap-3">
        <span
          class="mono hidden text-[11px] text-[var(--ink-mute)] md:inline"
          data-testid="logs-refresh-hint"
        >
          auto-refresh 5s
        </span>
        <select
          class="mono flex-shrink-0 self-center rounded border border-[var(--line-strong)] bg-[var(--bg-2)] px-2 py-1 text-[11px] text-[var(--ink)] hover:bg-[var(--bg-3)] focus:outline-none focus:ring-1 focus:ring-[var(--accent)] disabled:opacity-40 disabled:cursor-not-allowed"
          data-testid="logs-export-window"
          aria-label="Time window of the diagnostics export"
          [disabled]="diagnosticsExporting()"
          (change)="onExportWindowChange($event)"
        >
          @for (opt of exportWindows; track opt.value) {
            <option [value]="opt.value" [selected]="opt.value === exportWindow()">
              {{ opt.label }}
            </option>
          }
        </select>
        <button
          type="button"
          class="mono flex-shrink-0 self-center rounded border border-[var(--line-strong)] bg-[var(--bg-2)] px-2 py-1 text-[11px] text-[var(--ink)] hover:bg-[var(--bg-3)] disabled:opacity-40 disabled:cursor-not-allowed"
          data-testid="logs-export"
          [disabled]="diagnosticsExporting() || !project()"
          (click)="exportDiagnostics()"
          appTooltip="Collects app logs, container logs, and system info from the chosen time window into a sanitized ZIP (no tokens or secrets)."
          placement="bottom"
        >
          {{ diagnosticsExporting() ? 'exporting…' : 'Export diagnostics' }}
        </button>
        @if (!project()) {
          <span
            class="mono hidden text-[11px] text-[var(--ink-mute)] lg:inline"
            data-testid="logs-export-hint"
          >
            Choose a project to export diagnostics
          </span>
        }
        <app-project-filter [(selected)]="project" />
      </div>
    </div>

    @if (error()) {
      <div
        class="border-b border-[var(--line)] bg-[var(--bg-1)] px-4 py-2 md:px-6"
        data-testid="export-error"
        role="alert"
      >
        <div
          class="rounded ring-1 ring-red-500/40 bg-red-500/[0.06] px-3 py-2 text-[12px] text-red-300 mono"
        >
          {{ error() }}
        </div>
      </div>
    }

    <div
      class="flex min-h-0 flex-1 flex-col overflow-hidden"
      role="tabpanel"
      tabindex="0"
      [id]="'system-panel-' + tab()"
      [attr.aria-labelledby]="'system-tab-' + tab()"
    >
      @if (tab() === 'health') {
        <app-health-view class="flex-1 overflow-y-auto" />
      } @else {
        <app-logs-view
          *appRecreateOn="project()"
          class="flex min-h-0 flex-1 flex-col overflow-hidden"
          [project]="project()"
        />
      }
    </div>

    <app-modal-overlay
      [open]="exportDialogOpen()"
      kicker="✓ export complete"
      kickerColor="green"
      modalTitle="Diagnostics archive saved"
      body="The sanitized ZIP is ready. Share the path below with support or attach the file directly."
      [note]="diagnosticsPath()"
      [primaryLabel]="copyButtonLabel()"
      secondaryLabel="close"
      testId="export-diagnostics-overlay"
      primaryTestId="export-diagnostics-copy"
      secondaryTestId="export-diagnostics-close"
      (primary)="copyDiagnosticsPath()"
      (secondary)="closeExportDialog()"
      (closed)="closeExportDialog()"
    />
  `,
  host: {
    class: 'flex h-full flex-1 flex-col overflow-hidden bg-[var(--bg)] text-[var(--ink)]',
  },
})
export class SystemComponent {
  private readonly tauri = inject(TauriService);
  private readonly systemHealth = inject(SystemHealthService);

  protected readonly tabs = TABS;
  protected readonly exportWindows = EXPORT_WINDOWS;
  readonly tab = signal<SystemTab>('health');
  protected readonly project = signal<string | null>(null);
  readonly attention = computed(() => attentionCount(this.systemHealth.health()));
  readonly exportWindow = signal<ExportWindow>(DEFAULT_EXPORT_WINDOW);
  readonly diagnosticsExporting = signal(false);
  readonly diagnosticsPath = signal('');
  readonly exportDialogOpen = signal(false);
  readonly diagnosticsCopied = signal(false);
  readonly error = signal('');
  readonly copyButtonLabel = computed(() => (this.diagnosticsCopied() ? 'copied ✓' : 'copy path'));
  protected select(id: SystemTab): void {
    this.tab.set(id);
  }
  protected onTabKeydown(event: KeyboardEvent): void {
    const ids = TABS.map((t) => t.id);
    const next = KEY_TARGETS.get(event.key)?.(ids.indexOf(this.tab()), ids.length);
    if (next === undefined) return;
    event.preventDefault();
    this.select(ids[next]);
    const list = (event.currentTarget as HTMLElement | null)?.parentElement;
    list?.querySelector<HTMLElement>(`#system-tab-${ids[next]}`)?.focus();
  }

  protected async exportDiagnostics(): Promise<void> {
    const project = this.project();
    if (!project) return;
    this.diagnosticsExporting.set(true);
    this.diagnosticsPath.set('');
    this.diagnosticsCopied.set(false);
    this.error.set('');
    try {
      const path = await exportDiagnostics<string>(this.tauri, {
        project,
        window: this.exportWindow(),
      });
      const trimmed = (path ?? '').trim();
      this.diagnosticsPath.set(trimmed);
      if (trimmed.length > 0) {
        this.exportDialogOpen.set(true);
      }
    } catch (e: unknown) {
      this.error.set(e instanceof Error ? e.message : String(e));
    } finally {
      this.diagnosticsExporting.set(false);
    }
  }

  protected onExportWindowChange(event: Event): void {
    const value = (event.target as HTMLSelectElement | null)?.value;
    const chosen = EXPORT_WINDOWS.find((w) => w.value === value);
    if (chosen) this.exportWindow.set(chosen.value);
  }
  protected async copyDiagnosticsPath(): Promise<void> {
    const path = this.diagnosticsPath();
    if (!path) return;
    try {
      await navigator.clipboard.writeText(path);
      this.diagnosticsCopied.set(true);
    } catch (e: unknown) {
      this.error.set(e instanceof Error ? e.message : String(e));
      this.exportDialogOpen.set(false);
    }
  }
  protected closeExportDialog(): void {
    this.exportDialogOpen.set(false);
    this.diagnosticsCopied.set(false);
  }
}

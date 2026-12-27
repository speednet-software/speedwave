import {
  ChangeDetectionStrategy,
  Component,
  ElementRef,
  Injector,
  OnDestroy,
  OnInit,
  ViewChild,
  afterNextRender,
  computed,
  inject,
  signal,
} from '@angular/core';
import { TauriService } from '../services/tauri.service';
import { getAllLogs } from '../services/tauri-commands.generated';
import { ProjectStateService } from '../services/project-state.service';
import { HEALTH_REFRESH_INTERVAL_MS, SystemHealthService } from '../services/system-health.service';
import { TooltipDirective } from '../shared/tooltip.directive';
import { composeLogSources, otherLogProjects } from '../system/health-summary';

/** Log severity levels recognised by the logs-view filter chips. */
export type LogLevel = 'all' | 'debug' | 'info' | 'warn' | 'error';

/** One parsed log line: source, level, timestamp, message. */
export interface LogLine {
  time: string;
  source: string;
  level: LogLevel;
  message: string;
}

/** Filter state for level + source combined. `'all'` means no filter. */
export interface LogFilters {
  level: LogLevel;
  source: string;
}

/** How many lines to request from the backend on each fetch. */
export const LOGS_TAIL_LINES = 500;

/** Available level chips rendered in the toolbar. */
export const LEVEL_CHIPS: readonly LogLevel[] = ['all', 'debug', 'info', 'warn', 'error'];

const COMPOSE_RE = /^([\w.-]+)\s*\|\s*(.*)$/;
const BRACKETED_TIME_RE =
  /^\[(\d{2}:\d{2}:\d{2}(?:\.\d+)?|\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(?:\.\d+)?(?:Z|[+-]\d{2}:?\d{2})?)\]\s*(.*)$/;
const ISO_TIME_RE =
  /^(\d{4}-\d{2}-\d{2}[T ]\d{2}:\d{2}:\d{2}(?:\.\d+)?(?:Z|[+-]\d{2}:?\d{2})?)\s+(.*)$/;
/** A parseable ISO date+time prefix — `formatTime` parses it and re-renders in the host's local zone. */
const FORMAT_TIME_ISO_RE = /^\d{4}-\d{2}-\d{2}[T ]\d{2}:\d{2}:\d{2}/;
/** Bare `HH:MM:SS` (no day, no zone) from external tooling — dated with today's date as a hint. */
const FORMAT_TIME_HMS_RE = /^(\d{2}:\d{2}:\d{2})/;
const LEVEL_RE = /^(DEBUG|INFO|WARN|WARNING|ERROR|TRACE)\s+(.*)$/i;
/** Drain prefix the Rust `log_file` writer puts on captured stdout/stderr lines — pure noise in the message. */
const DRAIN_PREFIX_RE = /^(?:STDOUT|STDERR): (.*)$/;

/**
 * Parse a single compose-log line into `LogLine`. Tolerant — never throws.
 * @param raw - A single log line as emitted by `get_all_logs`.
 */
export function parseLogLine(raw: string): LogLine {
  const trimmed = raw.trim();
  if (!trimmed) {
    return { time: '', source: 'log', level: 'info', message: '' };
  }
  const composeMatch = COMPOSE_RE.exec(trimmed);
  const source = composeMatch ? composeMatch[1] : 'log';
  const rest = composeMatch ? composeMatch[2] : trimmed;

  let time = '';
  let afterTime = rest;
  const headMatch = BRACKETED_TIME_RE.exec(rest) ?? ISO_TIME_RE.exec(rest);
  if (headMatch) {
    time = headMatch[1];
    afterTime = headMatch[2];
  }
  const drainMatch = DRAIN_PREFIX_RE.exec(afterTime);
  let cleaned = drainMatch ? drainMatch[1] : afterTime;
  const inlineMatch = BRACKETED_TIME_RE.exec(cleaned);
  if (inlineMatch) {
    if (!time) time = inlineMatch[1];
    cleaned = inlineMatch[2];
  }

  const levelMatch = LEVEL_RE.exec(cleaned);
  const level: LogLevel = levelMatch ? normalizeLevel(levelMatch[1]) : 'info';
  const message = levelMatch ? levelMatch[2] : cleaned;

  return { time, source, level, message };
}

/**
 * Normalise a raw level token to the small enum used by chips.
 * @param raw - Raw level token (e.g. `WARNING`, `TRACE`).
 */
function normalizeLevel(raw: string): LogLevel {
  const upper = raw.toUpperCase();
  if (upper === 'ERROR') return 'error';
  if (upper === 'WARN' || upper === 'WARNING') return 'warn';
  if (upper === 'DEBUG' || upper === 'TRACE') return 'debug';
  return 'info';
}

/**
 * Interleave per-source blocks into one chronological stream.
 * @param lines - Parsed log lines in backend (block) order.
 */
export function sortLogLinesByTime(lines: LogLine[]): LogLine[] {
  const keys: number[] = new Array<number>(lines.length).fill(NaN);
  let lastKey = NaN;
  for (let i = 0; i < lines.length; i++) {
    const t = lines[i].time ? Date.parse(lines[i].time) : NaN;
    if (!Number.isNaN(t)) lastKey = t;
    keys[i] = lastKey;
  }
  let nextKey = NaN;
  for (let i = lines.length - 1; i >= 0; i--) {
    if (!Number.isNaN(keys[i])) {
      nextKey = keys[i];
    } else if (!Number.isNaN(nextKey)) {
      keys[i] = nextKey;
    }
  }
  const keyed = lines.map((line, i) => ({ line, key: keys[i] }));
  return keyed
    .sort((a, b) => {
      if (Number.isNaN(a.key) && Number.isNaN(b.key)) return 0;
      if (Number.isNaN(a.key)) return -1;
      if (Number.isNaN(b.key)) return 1;
      return a.key - b.key;
    })
    .map((k) => k.line);
}

/**
 * Logs tab of the System screen: a filter toolbar above the merged log stream of the app and of the
 * containers of every project in the VM.
 */
@Component({
  selector: 'app-logs-view',
  imports: [TooltipDirective],
  changeDetection: ChangeDetectionStrategy.OnPush,
  template: `
    <div
      class="flex flex-wrap items-center gap-3 border-b border-[var(--line)] bg-[var(--bg-1)] px-4 py-2 md:px-6"
      data-testid="logs-filters"
    >
      <div
        class="mono flex overflow-hidden rounded border border-[var(--line)] text-[11px]"
        role="group"
        aria-label="Log level filter"
        data-testid="logs-level-chips"
      >
        @for (lvl of levelChips; track lvl) {
          <button
            type="button"
            class="px-2.5 py-1"
            [style.background]="filters().level === lvl ? 'var(--bg-2)' : 'transparent'"
            [style.color]="filters().level === lvl ? 'var(--ink)' : 'var(--ink-mute)'"
            [attr.aria-pressed]="filters().level === lvl"
            [attr.data-testid]="'logs-level-' + lvl"
            (click)="setLevel(lvl)"
          >
            {{ lvl }}
          </button>
        }
      </div>

      <label class="mono flex items-center gap-2 text-[11px] text-[var(--ink-mute)]">
        <span>source</span>
        <select
          class="mono min-w-[12rem] rounded border border-[var(--line)] bg-[var(--bg-2)] px-2 py-1 text-[11px] text-[var(--ink)] hover:bg-[var(--bg-3)] focus:outline-none focus:ring-1 focus:ring-[var(--accent)]"
          data-testid="logs-source-select"
          aria-label="Filter logs by source"
          [value]="filters().source"
          (change)="onSourceChange($event)"
        >
          @for (opt of sourceOptions(); track opt.value) {
            <option [value]="opt.value">{{ opt.label }}</option>
          }
        </select>
      </label>

      <button
        type="button"
        class="mono ml-auto flex-shrink-0 rounded border border-[var(--line-strong)] bg-[var(--bg-2)] px-2 py-1 text-[11px] text-[var(--ink)] hover:bg-[var(--bg-3)] disabled:opacity-50 disabled:cursor-not-allowed"
        appTooltip="Refresh"
        placement="bottom"
        data-testid="logs-refresh"
        [disabled]="loading()"
        (click)="refresh()"
      >
        Refresh
      </button>
    </div>

    @if (error()) {
      <div
        class="border-b border-[var(--line)] bg-[var(--bg-1)] px-4 py-2 md:px-6"
        data-testid="logs-error"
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
      #logScroll
      class="flex-1 overflow-y-auto bg-[var(--bg)] p-4 text-[12px] md:p-6"
      data-testid="logs-scroll"
      role="log"
      aria-live="polite"
      aria-label="Application logs"
    >
      <div class="mono w-full" data-testid="logs-list">
        @if (loading() && lines().length === 0) {
          <p
            class="mono text-[12px] text-[var(--ink-mute)] py-8 text-center"
            data-testid="logs-loading"
          >
            Loading logs…
          </p>
        } @else if (visibleLines().length === 0) {
          <p
            class="mono text-[12px] text-[var(--ink-mute)] py-8 text-center"
            data-testid="logs-empty"
          >
            @if (lines().length === 0) {
              No logs captured yet.
            } @else {
              No log lines match the selected filters.
            }
          </p>
        } @else {
          @for (line of visibleLines(); track $index) {
            <div
              class="flex items-start gap-3 py-1 hover:bg-[var(--bg-1)]"
              data-testid="logs-line"
              [style.background]="line.level === 'error' ? 'rgba(239, 68, 68, 0.05)' : null"
            >
              <span
                class="w-[152px] flex-shrink-0 text-[var(--ink-mute)] tabular-nums"
                data-testid="logs-time"
                [title]="line.time"
              >
                {{ formatTime(line.time) }}
              </span>
              <span
                class="hidden w-32 flex-shrink-0 truncate md:inline-block lg:w-48"
                [style.color]="sourceColour(line)"
                [title]="line.source"
                data-testid="logs-source"
              >
                {{ line.source }}
              </span>
              <span
                class="w-12 flex-shrink-0 md:w-14"
                [style.color]="levelColour(line)"
                data-testid="logs-level"
              >
                {{ line.level }}
              </span>
              <span
                class="min-w-0 flex-1 break-words"
                [style.color]="line.level === 'error' ? 'var(--red)' : 'var(--ink-dim)'"
                data-testid="logs-message"
              >
                {{ line.message }}
              </span>
            </div>
          }
          <div class="py-6 text-center">
            <span class="text-[11px] text-[var(--ink-mute)]">
              ▼ streaming · <span class="text-[var(--accent)]">live</span>
              <span class="caret ml-1"></span>
            </span>
          </div>
        }
      </div>
    </div>
  `,
  host: {
    class: 'flex h-full flex-1 flex-col overflow-hidden bg-[var(--bg)] text-[var(--ink)]',
  },
})
export class LogsViewComponent implements OnInit, OnDestroy {
  @ViewChild('logScroll') private logScroll: ElementRef<HTMLDivElement> | null = null;

  /** All parsed log lines from the most recent fetch. */
  readonly lines = signal<LogLine[]>([]);
  /** Active filter selection (level + source). */
  readonly filters = signal<LogFilters>({ level: 'all', source: 'all' });
  /** Loading state — true during the initial fetch. */
  readonly loading = signal<boolean>(true);
  /** Error message from the last fetch, empty when healthy. */
  readonly error = signal<string>('');
  private readonly systemHealth = inject(SystemHealthService);
  /** Distinct source names found in the current log set plus `'all'`. */
  readonly sources = computed<string[]>(() => {
    const distinct = new Set<string>(
      composeLogSources(this.systemHealth.health(), this.projectState.activeProject())
    );
    for (const line of this.lines()) distinct.add(line.source);
    return [
      'all',
      ...Array.from(distinct)
        .filter((s) => s !== 'all')
        .sort(),
    ];
  });

  /** Per-source line counts for the source select. */
  private readonly sourceCounts = computed<Map<string, number>>(() => {
    const counts = new Map<string, number>();
    for (const line of this.lines()) {
      counts.set(line.source, (counts.get(line.source) ?? 0) + 1);
    }
    return counts;
  });

  /** Source dropdown options with line counts (`all` shows the total). */
  readonly sourceOptions = computed<{ value: string; label: string }[]>(() => {
    const counts = this.sourceCounts();
    const total = this.lines().length;
    return this.sources().map((src) => {
      if (src === 'all') return { value: 'all', label: `all sources (${total})` };
      return { value: src, label: `${src} (${counts.get(src) ?? 0})` };
    });
  });

  /** Lines after applying the current filters. */
  readonly visibleLines = computed<LogLine[]>(() => {
    const f = this.filters();
    return this.lines().filter((l) => {
      if (f.level !== 'all' && l.level !== f.level) return false;
      if (f.source !== 'all' && l.source !== f.source) return false;
      return true;
    });
  });

  readonly levelChips = LEVEL_CHIPS;

  protected readonly projectState = inject(ProjectStateService);
  private readonly tauri = inject(TauriService);
  private readonly injector = inject(Injector);
  private unsubProjectSettled: (() => void) | null = null;
  /** Live-tail poll handle — re-fetches the log buffer on the health cadence. */
  private logsTimer: ReturnType<typeof setInterval> | null = null;
  /** Guard: a silent poll skips when the previous fetch hasn't returned yet. */
  private refreshInFlight = false;
  /** Last raw response — silent polls bail out when the buffer is byte-identical. */
  private lastRaw = '';

  /**
   * Kicks off the initial log fetch + health refresh + polling, re-running when the project settles.
   */
  async ngOnInit(): Promise<void> {
    await this.systemHealth.ensurePolling();
    await this.refresh();
    this.logsTimer = setInterval(() => void this.refresh(true), HEALTH_REFRESH_INTERVAL_MS);
    this.unsubProjectSettled = this.projectState.onProjectSettled(() => {
      void this.refresh();
    });
  }

  /** Cancels the project-settled subscription and the live-tail poll. */
  ngOnDestroy(): void {
    if (this.unsubProjectSettled) {
      this.unsubProjectSettled();
      this.unsubProjectSettled = null;
    }
    if (this.logsTimer) {
      clearInterval(this.logsTimer);
      this.logsTimer = null;
    }
  }

  /** Pin the log surface to the bottom after Angular commits new rows. */
  private scrollToBottom(): void {
    afterNextRender(
      {
        write: () => {
          const el = this.logScroll?.nativeElement;
          if (el) el.scrollTop = el.scrollHeight;
        },
      },
      { injector: this.injector }
    );
  }

  /** True when the log scroll region is at (or within ~50px of) the bottom. */
  private isAtBottom(): boolean {
    const el = this.logScroll?.nativeElement;
    if (!el) return true;
    return el.scrollHeight - el.scrollTop - el.clientHeight < 50;
  }

  /**
   * Re-fetch + re-parse the merged buffer. `silent`: no spinner; sticky scroll only.
   * @param silent - True for the background poll.
   */
  protected async refresh(silent = false): Promise<void> {
    if (silent && this.refreshInFlight) return;
    const project = this.projectState.activeProject();
    if (!project) {
      if (this.projectState.status() === 'loading') {
        if (!silent) this.loading.set(true);
        this.error.set('');
      } else if (!silent) {
        this.loading.set(false);
        this.error.set('No active project');
      }
      return;
    }
    const stickToBottom = silent ? this.isAtBottom() : true;
    if (!silent) this.loading.set(true);
    this.refreshInFlight = true;
    try {
      const raw = await getAllLogs<string>(this.tauri, {
        project,
        tail: LOGS_TAIL_LINES,
        alsoProjects: otherLogProjects(this.systemHealth.health(), project),
      });
      this.error.set('');
      if (silent && raw === this.lastRaw) return;
      this.lastRaw = raw;
      const parsed = sortLogLinesByTime(
        raw
          .split(/\r?\n/)
          .filter((l) => l.length > 0)
          .map(parseLogLine)
      );
      this.lines.set(parsed);
      if (stickToBottom) this.scrollToBottom();
      this.reconcileSourceFilter();
    } catch (e: unknown) {
      this.error.set(e instanceof Error ? e.message : String(e));
    } finally {
      this.refreshInFlight = false;
      if (!silent) this.loading.set(false);
    }
  }

  /**
   * Renders the time column in the host's local timezone (`YYYY-MM-DD HH:MM:SS`): an ISO stamp
   * (`Z`/`±HH:MM`) is re-rendered locally, a bare `HH:MM:SS[.ms]` is dated with today; raw value stays in `[title]`.
   * @param raw - the parsed `time` field from a log line
   */
  protected formatTime(raw: string): string {
    if (!raw) return '';
    if (FORMAT_TIME_ISO_RE.test(raw)) {
      const d = new Date(raw);
      if (!Number.isNaN(d.getTime())) {
        const p2 = (n: number) => String(n).padStart(2, '0');
        return (
          `${d.getFullYear()}-${p2(d.getMonth() + 1)}-${p2(d.getDate())} ` +
          `${p2(d.getHours())}:${p2(d.getMinutes())}:${p2(d.getSeconds())}`
        );
      }
    }
    const hmsMatch = FORMAT_TIME_HMS_RE.exec(raw);
    if (hmsMatch) return `${this.todayIso()} ${hmsMatch[1]}`;
    return raw;
  }

  /** Today's date in ISO `YYYY-MM-DD` form — extracted for ease of mocking in tests. */
  protected todayIso(): string {
    return new Date().toISOString().slice(0, 10);
  }

  /**
   * Returns the colour token used for a log line's source label.
   * @param line - the parsed log line
   */
  protected sourceColour(line: LogLine): string {
    if (line.level === 'error') return 'var(--red)';
    if (line.level === 'warn') return 'var(--amber)';
    return 'var(--accent)';
  }

  /**
   * Returns the colour token used for a log line's level label.
   * @param line - the parsed log line
   */
  protected levelColour(line: LogLine): string {
    if (line.level === 'error') return 'var(--red)';
    if (line.level === 'warn') return 'var(--amber)';
    return 'var(--ink-mute)';
  }

  /**
   * Select a level chip.
   * @param level - Level to filter on, or `'all'` to disable the filter.
   */
  protected setLevel(level: LogLevel): void {
    this.filters.update((f) => ({ ...f, level }));
  }

  /**
   * Select a source from the dropdown.
   * @param source - Source to filter on, or `'all'` to disable the filter.
   */
  protected setSource(source: string): void {
    this.filters.update((f) => ({ ...f, source }));
  }

  /**
   * Native `<select>` change handler — narrows `EventTarget` to `HTMLSelectElement`.
   * @param event - DOM change event from the source dropdown.
   */
  protected onSourceChange(event: Event): void {
    const target = event.target as HTMLSelectElement | null;
    if (target) this.setSource(target.value);
  }

  /** Fall back to `all` if the active source filter is neither in the latest log set nor a service of the report. */
  private reconcileSourceFilter(): void {
    const active = this.filters().source;
    if (active === 'all') return;
    if (this.sources().includes(active)) return;
    this.filters.update((f) => ({ ...f, source: 'all' }));
  }
}

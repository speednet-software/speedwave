import {
  ChangeDetectionStrategy,
  Component,
  OnDestroy,
  OnInit,
  computed,
  inject,
  signal,
} from '@angular/core';
import { RouterLink } from '@angular/router';
import { HealthStoreService } from '../services/health-store.service';
import { projectSectionPath } from '../projects/project-sections';
import { SystemHealthService } from '../services/system-health.service';
import { IconComponent } from '../shared/icon.component';
import { ModalOverlayComponent } from '../shell/modal-overlay/modal-overlay.component';
import type {
  BridgeHealth,
  BridgeState,
  PiiNerState,
  ProjectHealth,
  ServiceHealth,
  ServiceState,
} from '../models/health';
import {
  confirmationBody,
  elapsedSince,
  healthSummary,
  healthTotals,
  needsAttention,
  piiNerDetail,
  projectRuns,
  sessionsPhrase,
} from './health-summary';
import {
  mcpOsMemoryText,
  memoryPanel,
  projectMemoryText,
  serviceMemoryCell,
  serviceMemoryHot,
  vmDetail,
  vmMemoryHot,
} from './memory-summary';

const DURATION_TICK_MS = 30_000;

const TONE_COLOURS = {
  ok: 'var(--green)',
  attention: 'var(--amber)',
  failed: 'var(--red)',
  neutral: 'var(--ink-mute)',
};

const SERVICE_COLOURS: Record<ServiceState, string> = {
  running: 'var(--green)',
  exited: 'var(--red)',
  not_created: 'var(--amber)',
  stopped: 'var(--ink-mute)',
};

const PII_COLOURS: Record<PiiNerState, string> = {
  ready: 'var(--green)',
  running: 'var(--green)',
  failed: 'var(--red)',
  loading: 'var(--amber)',
  stopped: 'var(--ink-mute)',
};

const BRIDGE_COLOURS: Record<BridgeState, string> = {
  connected: 'var(--green)',
  listening: 'var(--amber)',
  failed: 'var(--red)',
};

const PROJECT_COLOURS = [
  'var(--teal)',
  'var(--violet)',
  'var(--rose)',
  'color-mix(in srgb, var(--teal) 50%, var(--ink))',
  'color-mix(in srgb, var(--violet) 50%, var(--ink))',
];

const STATE_LABELS: Record<ServiceState, string> = {
  running: 'running',
  exited: 'exited',
  stopped: 'stopped',
  not_created: 'not created',
};

const START_LABELS: Record<ServiceState, string> = {
  running: 'Restart',
  exited: 'Restart',
  stopped: 'Start',
  not_created: 'Create',
};

type HealthFilter = 'all' | 'attention';

interface PendingOperation {
  title: string;
  confirmLabel: string;
  body: string;
  run: () => Promise<void>;
}

interface OperationSpec {
  title?: string;
  confirmLabel?: string;
  key: string;
  sessions: ProjectHealth | null;
}

/** Health tab of the System screen: host workers and every project stack in the VM, with restart and stop. */
@Component({
  selector: 'app-health-view',
  imports: [IconComponent, ModalOverlayComponent, RouterLink],
  changeDetection: ChangeDetectionStrategy.OnPush,
  template: `
    <div class="mx-auto flex max-w-[1040px] flex-col gap-5 px-4 py-5 md:px-6">
      @if (report(); as r) {
        @if (mdmApplied().length > 0) {
          <div
            class="flex items-center justify-between gap-3 rounded border border-[var(--line)] bg-[var(--bg-1)] px-3 py-2 text-[12px] mono"
            data-testid="system-mdm-applied"
            role="status"
          >
            <span>Organization settings applied: {{ mdmApplied().join(', ') }}</span>
            <button
              type="button"
              class="text-[var(--ink-mute)] hover:text-[var(--ink)]"
              data-testid="system-mdm-dismiss"
              (click)="dismissMdmApplied()"
            >
              Dismiss
            </button>
          </div>
        }

        @if (r.read_error) {
          <div
            class="flex flex-wrap items-start gap-3 rounded border border-red-500/40 bg-red-500/[0.06] px-3 py-2.5 text-[12.5px]"
            role="alert"
            data-testid="health-read-error"
          >
            <span class="dot mt-1.5" style="background: var(--red)" aria-hidden="true"></span>
            <div class="min-w-0 flex-1">
              <strong class="font-semibold text-[var(--ink)]">Could not read the containers</strong>
              <p class="mono mt-0.5 break-words text-[11.5px] text-[var(--ink-dim)]">
                {{ r.read_error }}
              </p>
              <p class="mt-0.5 text-[11.5px] text-[var(--ink-mute)]">
                The projects below are from the last successful read.
              </p>
            </div>
            <button
              type="button"
              class="mono rounded border border-[var(--line-strong)] bg-[var(--bg-2)] px-2.5 py-1 text-[11px] text-[var(--ink)] hover:bg-[var(--bg-3)]"
              data-testid="health-retry"
              (click)="retry()"
            >
              Retry
            </button>
          </div>
        }

        @if (actionError()) {
          <div
            class="flex items-start gap-3 rounded border border-red-500/40 bg-red-500/[0.06] px-3 py-2.5 text-[12.5px]"
            role="alert"
            data-testid="health-action-error"
          >
            <span class="dot mt-1.5" style="background: var(--red)" aria-hidden="true"></span>
            <p class="mono min-w-0 flex-1 break-words text-[11.5px] text-[var(--ink-dim)]">
              {{ actionError() }}
            </p>
            <button
              type="button"
              class="mono text-[11px] text-[var(--ink-mute)] hover:text-[var(--ink)]"
              (click)="actionError.set('')"
            >
              Dismiss
            </button>
          </div>
        }

        <div class="flex flex-wrap items-center gap-x-4 gap-y-2" data-testid="health-summary">
          <span class="flex items-center gap-2 text-[14px] font-semibold text-[var(--ink)]">
            <span class="dot" [style.background]="summaryColour()" aria-hidden="true"></span>
            <span data-testid="health-summary-text">{{ summary().text }}</span>
          </span>
          <span class="text-[12px] text-[var(--ink-dim)]" data-testid="health-summary-meta">
            {{ metaText() }}
          </span>
          <div
            class="mono ml-auto flex overflow-hidden rounded border border-[var(--line)] text-[11px]"
            role="group"
            aria-label="Show services"
          >
            <button
              type="button"
              class="px-2.5 py-1"
              [style.background]="filter() === 'all' ? 'var(--bg-2)' : 'transparent'"
              [style.color]="filter() === 'all' ? 'var(--ink)' : 'var(--ink-mute)'"
              [attr.aria-pressed]="filter() === 'all'"
              data-testid="health-filter-all"
              (click)="filter.set('all')"
            >
              All
            </button>
            <button
              type="button"
              class="px-2.5 py-1"
              [style.background]="filter() === 'attention' ? 'var(--bg-2)' : 'transparent'"
              [style.color]="filter() === 'attention' ? 'var(--ink)' : 'var(--ink-mute)'"
              [attr.aria-pressed]="filter() === 'attention'"
              data-testid="health-filter-attention"
              (click)="filter.set('attention')"
            >
              Needs attention
            </button>
          </div>
        </div>

        @if (memory(); as m) {
          <section aria-labelledby="health-memory-title">
            <h2
              id="health-memory-title"
              class="mono mb-2 text-[11px] font-semibold uppercase tracking-widest text-[var(--ink-mute)]"
            >
              Memory
            </h2>
            <div
              class="flex flex-col gap-2.5 rounded border p-3"
              [class.border-[var(--line)]]="!m.hot"
              [class.border-[var(--amber)]]="m.hot"
              [class.bg-[var(--amber-soft)]]="m.hot"
              [class.border-dashed]="m.failure !== null"
              data-testid="health-memory"
            >
              <div class="flex flex-wrap items-baseline gap-x-4 gap-y-1">
                <span
                  class="text-[15px] font-semibold text-[var(--ink)]"
                  data-testid="health-memory-title"
                >
                  {{ m.title }}
                  @if (m.percent !== null) {
                    <span
                      class="mono ml-1 text-[12px] font-normal"
                      [style.color]="m.hot ? 'var(--amber)' : 'var(--ink-dim)'"
                      >{{ m.percent }}%</span
                    >
                  }
                </span>
                @if (m.hot) {
                  <span
                    class="mono rounded border border-[var(--amber)] px-1.5 py-0.5 text-[10.5px] text-[var(--amber)]"
                    data-testid="health-memory-warning"
                    >VM memory nearly full</span
                  >
                }
                @if (m.failure; as failure) {
                  <span
                    class="mono break-words text-[11.5px] text-[var(--ink-dim)]"
                    data-testid="health-memory-error"
                    >{{ failure }}</span
                  >
                }
              </div>
              @if (m.segments.length > 0) {
                <div
                  class="flex h-3 overflow-hidden rounded-sm bg-[var(--bg-3)]"
                  role="img"
                  [attr.aria-label]="m.title"
                  data-testid="health-memory-bar"
                >
                  @for (segment of m.segments; track segment.label) {
                    <i
                      class="block h-full border-r border-[var(--bg)]"
                      [style.width.%]="segment.width"
                      [style.background]="segment.colour"
                    ></i>
                  }
                </div>
                <ul
                  class="flex flex-wrap gap-x-3.5 gap-y-1 text-[11.5px] text-[var(--ink-dim)]"
                  data-testid="health-memory-legend"
                >
                  @for (segment of m.segments; track segment.label) {
                    <li class="flex items-center gap-1.5">
                      <span
                        class="inline-block h-[9px] w-[9px] rounded-[2px]"
                        [class.border]="segment.free"
                        [class.border-[var(--line-strong)]]="segment.free"
                        [style.background]="segment.colour"
                        aria-hidden="true"
                      ></span>
                      {{ segment.label }}
                      <span class="mono">{{ segment.value }}</span>
                    </li>
                  }
                </ul>
              }
              <dl class="flex flex-wrap gap-x-4 gap-y-1" data-testid="health-memory-lines">
                @for (line of m.lines; track line.label) {
                  <div class="flex items-baseline gap-1.5">
                    <dt class="text-[11.5px] text-[var(--ink-mute)]">{{ line.label }}</dt>
                    <dd class="mono text-[12px] text-[var(--ink-dim)]">{{ line.value }}</dd>
                  </div>
                }
              </dl>
              @if (m.failure !== null) {
                <p class="text-[11.5px] text-[var(--ink-mute)]">
                  Service states below are current; memory figures come back on the next successful
                  read.
                </p>
              }
              @if (m.vmProcess; as note) {
                <p
                  class="text-[11.5px] text-[var(--ink-mute)]"
                  data-testid="health-memory-vm-process"
                >
                  {{ note }}
                </p>
              }
            </div>
          </section>
        }

        <section aria-labelledby="health-host-title">
          <h2
            id="health-host-title"
            class="mono mb-2 text-[11px] font-semibold uppercase tracking-widest text-[var(--ink-mute)]"
          >
            Host
          </h2>
          <div
            class="grid grid-cols-1 overflow-hidden rounded border border-[var(--line)] sm:grid-cols-2"
            data-testid="health-host"
          >
            <div
              class="border-b border-[var(--line)] px-3 py-2.5 sm:border-r"
              data-testid="health-vm"
            >
              <div class="flex items-center gap-2 text-[13px] font-medium">
                <span class="dot" [style.background]="vmColour()" aria-hidden="true"></span>
                VM
                <span class="mono text-[11.5px] font-normal text-[var(--ink-dim)]">{{
                  r.vm.running ? 'running' : 'stopped'
                }}</span>
              </div>
              <div class="mono mt-1 text-[11.5px] text-[var(--ink-mute)]">{{ vmText() }}</div>
            </div>
            <div class="border-b border-[var(--line)] px-3 py-2.5" data-testid="health-pii-ner">
              <div class="flex items-center gap-2 text-[13px] font-medium">
                <span class="dot" [style.background]="piiColour()" aria-hidden="true"></span>
                PII NER detector
                <span class="mono text-[11.5px] font-normal text-[var(--ink-dim)]">{{
                  r.host.pii_ner.state
                }}</span>
              </div>
              <div class="mono mt-1 text-[11.5px] text-[var(--ink-mute)]">{{ piiDetail() }}</div>
            </div>
            <div
              class="border-b border-[var(--line)] px-3 py-2.5 sm:border-b-0 sm:border-r"
              data-testid="health-mcpos"
            >
              <div class="flex items-center gap-2 text-[13px] font-medium">
                <span
                  class="dot"
                  [style.background]="r.host.mcp_os.running ? 'var(--green)' : 'var(--ink-mute)'"
                  aria-hidden="true"
                ></span>
                mcp-os
                <span class="mono text-[11.5px] font-normal text-[var(--ink-dim)]">{{
                  r.host.mcp_os.running ? 'running' : 'stopped'
                }}</span>
              </div>
              @if (mcpOsMemory()) {
                <div class="mono mt-1 text-[11.5px] text-[var(--ink-mute)]">
                  {{ mcpOsMemory() }}
                </div>
              }
            </div>
            <div class="px-3 py-2.5" data-testid="health-bridge">
              <div class="flex items-center gap-2 text-[13px] font-medium">
                <span
                  class="dot"
                  [style.background]="
                    bridgeCount().connected > 0 ? 'var(--green)' : 'var(--ink-mute)'
                  "
                  aria-hidden="true"
                ></span>
                IDE bridge
                <span
                  class="mono text-[11.5px] font-normal text-[var(--ink-dim)]"
                  data-testid="health-bridge-count"
                  >{{ bridgeCount().connected }}/{{ bridgeCount().running }} connected</span
                >
              </div>
              <div class="mono mt-1 text-[11.5px] text-[var(--ink-mute)]">
                {{
                  r.host.detected_ides.length === 0
                    ? 'no IDE detected'
                    : r.host.detected_ides.length + ' detected'
                }}
              </div>
            </div>
          </div>
        </section>

        @if (bridges().length > 0) {
          <section aria-labelledby="health-bridges-title">
            <h2
              id="health-bridges-title"
              class="mono mb-2 text-[11px] font-semibold uppercase tracking-widest text-[var(--ink-mute)]"
            >
              Bridges
            </h2>
            <div class="overflow-x-auto rounded border border-[var(--line)]">
              <table class="w-full text-left text-[12.5px]" data-testid="health-bridges">
                <thead class="mono bg-[var(--bg-1)] text-[11px] text-[var(--ink-mute)]">
                  <tr>
                    <th scope="col" class="px-3 py-2 font-medium">project</th>
                    <th scope="col" class="px-3 py-2 font-medium">bridge</th>
                    <th scope="col" class="px-3 py-2 font-medium">port</th>
                    <th scope="col" class="px-3 py-2 font-medium">status</th>
                  </tr>
                </thead>
                <tbody>
                  @for (b of bridges(); track b.project + '/' + b.bridge) {
                    <tr
                      class="border-t border-[var(--line)]"
                      [attr.data-testid]="'health-bridge-' + b.project + '-' + b.bridge"
                    >
                      <td class="px-3 py-2">{{ b.project }}</td>
                      <td class="mono px-3 py-2">{{ b.bridge }}</td>
                      <td class="mono px-3 py-2" data-testid="health-bridge-port">
                        {{ b.port ?? '' }}
                      </td>
                      <td class="px-3 py-2">
                        <span class="flex items-center gap-2">
                          <span
                            class="dot"
                            [style.background]="bridgeColour(b)"
                            aria-hidden="true"
                          ></span>
                          <span class="mono" data-testid="health-bridge-state">{{ b.state }}</span>
                        </span>
                        @if (b.state === 'failed' && b.error) {
                          <span
                            class="mono mt-0.5 block break-words text-[11.5px] text-[var(--ink-dim)]"
                            data-testid="health-bridge-error"
                            >{{ b.error }}</span
                          >
                        }
                        @if (b.bridge === 'ide' && b.state === 'listening' && hasDetectedIde()) {
                          <a
                            [routerLink]="idePath(b.project)"
                            class="mono text-[11.5px] text-[var(--accent)] hover:underline"
                            data-testid="bridge-connect-link"
                            >connect</a
                          >
                        }
                      </td>
                    </tr>
                  }
                </tbody>
              </table>
            </div>
          </section>
        }

        <section aria-labelledby="health-projects-title">
          <h2
            id="health-projects-title"
            class="mono mb-2 text-[11px] font-semibold uppercase tracking-widest text-[var(--ink-mute)]"
          >
            Projects
          </h2>
          @if (!r.vm.running) {
            <div
              class="rounded border border-dashed border-[var(--line-strong)] px-6 py-7 text-center text-[var(--ink-dim)]"
              data-testid="health-vm-stopped"
            >
              <strong class="mb-1 block text-[14px] text-[var(--ink)]"
                >The VM is not running</strong
              >
              No project containers exist until the VM starts. Opening a project in Desktop or with
              the CLI starts it.
            </div>
          } @else if (visibleProjects().length === 0) {
            <div
              class="rounded border border-dashed border-[var(--line-strong)] px-6 py-7 text-center text-[var(--ink-dim)]"
              data-testid="health-no-projects"
            >
              @if (filter() === 'attention') {
                No service needs attention.
                @if (vmHot()) {
                  VM memory is nearly full.
                }
              } @else {
                No project has containers in the VM.
              }
            </div>
          }
          @for (p of visibleProjects(); track p.name) {
            <section
              class="mb-3 overflow-hidden rounded border border-[var(--line)]"
              [attr.data-testid]="'health-project-' + p.name"
            >
              <div
                class="flex flex-wrap items-center gap-x-3 gap-y-1.5 bg-[var(--bg-1)] px-3 py-2.5"
                [class.border-b]="!isCollapsed(p.name)"
                [class.border-[var(--line)]]="!isCollapsed(p.name)"
              >
                <button
                  type="button"
                  class="grid h-5 w-5 place-items-center text-[var(--ink-mute)] hover:text-[var(--ink)]"
                  [attr.aria-expanded]="!isCollapsed(p.name)"
                  [attr.aria-controls]="'health-rows-' + p.name"
                  [attr.aria-label]="(isCollapsed(p.name) ? 'Expand ' : 'Collapse ') + p.name"
                  [attr.data-testid]="'health-toggle-' + p.name"
                  (click)="toggle(p.name)"
                >
                  <app-icon
                    [name]="isCollapsed(p.name) ? 'chevron-right' : 'chevron-down'"
                    class="h-3 w-3"
                  />
                </button>
                <span class="flex items-center gap-2 text-[13.5px] font-semibold text-[var(--ink)]">
                  <span class="dot" [style.background]="projectColour(p)" aria-hidden="true"></span>
                  {{ p.name }}
                </span>
                <span class="text-[12px] text-[var(--ink-dim)]" data-testid="health-project-who">
                  @if (!p.in_config) {
                    not in your projects
                  } @else {
                    {{ whoText(p) }}
                  }
                </span>
                @if (projectMemory(p); as total) {
                  <span
                    class="mono inline-flex items-center gap-1.5 rounded border border-[var(--line-strong)] px-1.5 py-0.5 text-[10.5px] text-[var(--ink-dim)]"
                    data-testid="health-project-memory"
                  >
                    <span
                      class="dot"
                      [style.background]="memoryColour(p)"
                      aria-hidden="true"
                    ></span>
                    {{ total }} RAM
                  </span>
                }
                <div class="ml-auto flex gap-1.5">
                  @if (p.in_config && runs(p)) {
                    <button
                      type="button"
                      class="mono rounded border border-[var(--line-strong)] bg-[var(--bg-2)] px-2.5 py-1 text-[11px] text-[var(--ink)] hover:bg-[var(--bg-3)] disabled:opacity-50"
                      [disabled]="isBusy(p.name)"
                      [attr.data-testid]="'health-restart-project-' + p.name"
                      (click)="restartProject(p)"
                    >
                      Restart project
                    </button>
                  }
                  @if (p.in_config && !runs(p)) {
                    <button
                      type="button"
                      class="mono rounded border border-[var(--line-strong)] bg-[var(--bg-2)] px-2.5 py-1 text-[11px] text-[var(--ink)] hover:bg-[var(--bg-3)] disabled:opacity-50"
                      [disabled]="isBusy(p.name)"
                      [attr.data-testid]="'health-start-project-' + p.name"
                      (click)="startProject(p)"
                    >
                      Start project
                    </button>
                  }
                  @if (!p.in_config || runs(p)) {
                    <button
                      type="button"
                      class="mono rounded border border-[var(--line-strong)] bg-transparent px-2.5 py-1 text-[11px] text-[var(--ink-dim)] hover:bg-[var(--bg-3)] hover:text-[var(--ink)] disabled:opacity-50"
                      [disabled]="isBusy(p.name)"
                      [attr.data-testid]="'health-stop-project-' + p.name"
                      (click)="stopProject(p)"
                    >
                      Stop project
                    </button>
                  }
                </div>
              </div>
              @if (!isCollapsed(p.name)) {
                <ul [id]="'health-rows-' + p.name">
                  @for (s of visibleServices(p); track s.name) {
                    <li
                      class="grid grid-cols-[minmax(0,1fr)_auto] items-center gap-x-3 gap-y-1 border-t border-[var(--line)] px-3 py-2 first:border-t-0 md:grid-cols-[11rem_minmax(0,1fr)_13rem_auto]"
                      [attr.data-testid]="'health-service-' + p.name + '-' + s.name"
                    >
                      <span class="flex items-center gap-2 text-[12.5px] font-medium mono">
                        <span
                          class="dot"
                          [style.background]="serviceColour(s)"
                          aria-hidden="true"
                        ></span>
                        {{ s.name }}
                      </span>
                      <span
                        class="order-last col-span-2 text-[12px] text-[var(--ink-dim)] md:order-none md:col-span-1"
                        data-testid="health-service-state"
                      >
                        <span
                          class="mono"
                          [style.color]="s.state === 'exited' ? 'var(--red)' : null"
                          >{{ stateLabel(s) }}</span
                        >
                        @if (stateDetail(s); as detail) {
                          <span class="text-[var(--ink-mute)]"> · {{ detail }}</span>
                        }
                        @if (s.restart_needed; as need) {
                          <span
                            class="mono ml-2 rounded border border-[var(--amber)] px-1.5 py-0.5 text-[10.5px] text-[var(--amber)]"
                            data-testid="health-restart-needed"
                            >restart needed</span
                          >
                          <span class="block text-[11px] text-[var(--ink-mute)]">{{
                            need.reason
                          }}</span>
                        }
                      </span>
                      <span
                        class="order-last col-span-2 flex flex-col gap-1 md:order-none md:col-span-1"
                        data-testid="health-service-memory"
                      >
                        @if (memoryCell(s); as cell) {
                          @if (cell.kind === 'usage') {
                            <span
                              class="mono text-[11.5px]"
                              [style.color]="cell.hot ? 'var(--amber)' : 'var(--ink-dim)'"
                              >{{ cell.used }}
                              <span [style.color]="cell.hot ? 'var(--amber)' : 'var(--ink-mute)'"
                                >/ {{ cell.limit }}
                                @if (cell.hot) {
                                  · {{ cell.percent }}%
                                }
                              </span></span
                            >
                            <span
                              class="block h-1 overflow-hidden rounded-sm bg-[var(--bg-3)]"
                              aria-hidden="true"
                            >
                              <i
                                class="block h-full"
                                [style.width.%]="cell.fill"
                                [style.background]="cell.hot ? 'var(--amber)' : 'var(--teal)'"
                              ></i>
                            </span>
                          } @else {
                            <span class="mono text-[11.5px] text-[var(--ink-mute)]">{{
                              cell.text
                            }}</span>
                          }
                        }
                      </span>
                      @if (p.in_config) {
                        <span class="flex justify-end gap-1">
                          <button
                            type="button"
                            class="mono rounded border border-[var(--line-strong)] bg-[var(--bg-2)] px-2 py-1 text-[11px] text-[var(--ink)] hover:bg-[var(--bg-3)] disabled:opacity-50"
                            [disabled]="isBusy(p.name, s.name)"
                            [attr.aria-label]="startLabel(s) + ' ' + s.name + ' in ' + p.name"
                            [attr.data-testid]="'health-restart-' + p.name + '-' + s.name"
                            (click)="restartService(p, s)"
                          >
                            {{ startLabel(s) }}
                          </button>
                          @if (s.state === 'running') {
                            <button
                              type="button"
                              class="mono rounded border border-[var(--line-strong)] bg-transparent px-2 py-1 text-[11px] text-[var(--ink-dim)] hover:bg-[var(--bg-3)] hover:text-[var(--ink)] disabled:opacity-50"
                              [disabled]="isBusy(p.name, s.name)"
                              [attr.aria-label]="'Stop ' + s.name + ' in ' + p.name"
                              [attr.data-testid]="'health-stop-' + p.name + '-' + s.name"
                              (click)="stopService(p, s)"
                            >
                              Stop
                            </button>
                          }
                        </span>
                      }
                    </li>
                  }
                </ul>
              }
            </section>
          }
        </section>
      } @else {
        <div class="flex items-center gap-2 text-[13px]" data-testid="health-checking">
          <span class="dot" style="background: var(--ink-mute)" aria-hidden="true"></span>
          <span class="text-[var(--ink-mute)]">checking system health…</span>
        </div>
      }
    </div>

    <app-modal-overlay
      [open]="pending() !== null"
      kicker="sessions will end"
      kickerColor="amber"
      [modalTitle]="pending()?.title ?? ''"
      [body]="pending()?.body ?? ''"
      [primaryLabel]="pending()?.confirmLabel ?? ''"
      secondaryLabel="Cancel"
      testId="health-confirm"
      primaryTestId="health-confirm-ok"
      secondaryTestId="health-confirm-cancel"
      (primary)="confirm()"
      (secondary)="cancel()"
      (closed)="cancel()"
    />
  `,
  host: { class: 'block' },
})
export class HealthViewComponent implements OnInit, OnDestroy {
  private readonly systemHealth = inject(SystemHealthService);
  private readonly store = inject(HealthStoreService);

  readonly report = this.systemHealth.health;
  protected readonly mdmApplied = this.store.mdmApplied;
  readonly filter = signal<HealthFilter>('all');
  readonly actionError = signal('');
  readonly pending = signal<PendingOperation | null>(null);

  private readonly collapsed = signal<ReadonlySet<string>>(new Set());
  private readonly busy = signal<ReadonlySet<string>>(new Set());
  private readonly now = signal(Date.now());
  private tick: ReturnType<typeof setInterval> | null = null;

  readonly summary = computed(() => {
    const report = this.report();
    return report ? healthSummary(report) : { text: '', tone: 'neutral' as const };
  });

  readonly summaryColour = computed(() => TONE_COLOURS[this.summary().tone]);

  readonly metaText = computed(() => {
    const { runningProjects, runningContainers } = healthTotals(this.report()?.projects ?? []);
    const projects = `${runningProjects} ${runningProjects === 1 ? 'project' : 'projects'}`;
    return `${projects} running in the VM · ${runningContainers} containers up`;
  });

  readonly visibleProjects = computed<ProjectHealth[]>(() => {
    const projects = this.report()?.projects ?? [];
    return this.filter() === 'all'
      ? projects
      : projects.filter((p) => p.services.some(needsAttention));
  });

  readonly bridges = computed<BridgeHealth[]>(() => this.report()?.bridges ?? []);

  readonly piiColour = computed(() => {
    const state = this.report()?.host.pii_ner.state;
    return state ? PII_COLOURS[state] : TONE_COLOURS.neutral;
  });

  readonly piiDetail = computed(() => {
    const pii = this.report()?.host.pii_ner;
    return pii ? piiNerDetail(pii) : '';
  });

  readonly ideBridges = computed(() =>
    (this.report()?.bridges ?? []).filter((b) => b.bridge === 'ide')
  );

  protected readonly vmHot = computed(() => {
    const report = this.report();
    return !!report && vmMemoryHot(report);
  });

  protected readonly vmColour = computed(() => {
    const report = this.report();
    const colours: [boolean, string][] = [
      [!report?.vm.running, 'var(--ink-mute)'],
      [this.vmHot(), 'var(--amber)'],
    ];
    return colours.find(([applies]) => applies)?.[1] ?? 'var(--green)';
  });

  protected readonly vmText = computed(() => {
    const report = this.report();
    return report ? vmDetail(report) : '';
  });

  protected readonly mcpOsMemory = computed(() => {
    const report = this.report();
    return report ? mcpOsMemoryText(report) : '';
  });

  private readonly projectColours = computed<ReadonlyMap<string, string>>(
    () =>
      new Map(
        (this.report()?.projects ?? []).map((p, i) => [
          p.name,
          PROJECT_COLOURS[i % PROJECT_COLOURS.length],
        ])
      )
  );

  protected readonly memory = computed(() => {
    const report = this.report();
    return report ? memoryPanel(report, this.projectColours()) : null;
  });

  readonly bridgeCount = computed(() => {
    const rows = this.ideBridges();
    return {
      connected: rows.filter((b) => b.state === 'connected').length,
      running: rows.filter((b) => b.state !== 'failed').length,
    };
  });

  readonly hasDetectedIde = computed(() => (this.report()?.host.detected_ides.length ?? 0) > 0);

  protected idePath(project: string): string {
    return projectSectionPath(project, 'ide');
  }

  /** Starts polling and the duration clock. */
  ngOnInit(): void {
    void this.systemHealth.ensurePolling();
    this.tick = setInterval(() => this.now.set(Date.now()), DURATION_TICK_MS);
  }

  /** Stops the clock. */
  ngOnDestroy(): void {
    if (this.tick !== null) {
      clearInterval(this.tick);
      this.tick = null;
    }
  }

  protected isCollapsed(name: string): boolean {
    return this.collapsed().has(name);
  }

  protected toggle(name: string): void {
    this.collapsed.update((set) => {
      const next = new Set(set);
      if (!next.delete(name)) next.add(name);
      return next;
    });
  }

  protected isBusy(project: string, service = ''): boolean {
    return this.busy().has(`${project}/`) || this.busy().has(`${project}/${service}`);
  }

  protected runs(project: ProjectHealth): boolean {
    return projectRuns(project);
  }

  protected visibleServices(project: ProjectHealth): ServiceHealth[] {
    return this.filter() === 'all' ? project.services : project.services.filter(needsAttention);
  }

  protected whoText(project: ProjectHealth): string {
    return sessionsPhrase(project.sessions);
  }

  protected projectColour(project: ProjectHealth): string {
    const services = project.services;
    const colours: [boolean, string][] = [
      [services.some((s) => s.state === 'exited'), 'var(--red)'],
      [
        services.some((s) => s.restart_needed !== null || s.state === 'not_created'),
        'var(--amber)',
      ],
      [projectRuns(project), 'var(--green)'],
    ];
    return colours.find(([applies]) => applies)?.[1] ?? 'var(--ink-mute)';
  }

  protected bridgeColour(bridge: BridgeHealth): string {
    return BRIDGE_COLOURS[bridge.state];
  }

  protected serviceColour(service: ServiceHealth): string {
    return serviceMemoryHot(service) ? 'var(--amber)' : SERVICE_COLOURS[service.state];
  }

  protected memoryCell(service: ServiceHealth): ReturnType<typeof serviceMemoryCell> {
    return serviceMemoryCell(service);
  }

  protected projectMemory(project: ProjectHealth): string {
    return projectMemoryText(project);
  }

  protected memoryColour(project: ProjectHealth): string {
    return this.projectColours().get(project.name) ?? TONE_COLOURS.neutral;
  }

  protected stateLabel(service: ServiceHealth): string {
    const coded = service.state === 'exited' && service.exit_code !== null;
    return coded ? `exited (code ${service.exit_code})` : STATE_LABELS[service.state];
  }

  protected stateDetail(service: ServiceHealth): string {
    const running = service.state === 'running';
    const at = running ? service.started_at : service.finished_at;
    const elapsed = service.state === 'not_created' ? '' : elapsedSince(at, this.now());
    const detail = running ? `up ${elapsed}` : `${elapsed} ago`;
    return elapsed ? detail : '';
  }

  protected dismissMdmApplied(): void {
    this.store.dismissMdmApplied();
  }

  protected retry(): void {
    void this.systemHealth.refresh();
  }

  protected restartService(project: ProjectHealth, service: ServiceHealth): void {
    const label = this.startLabel(service);
    this.perform(
      {
        title: `${label} ${service.name} in ${project.name}?`,
        confirmLabel: `${label} ${service.name}`,
        key: `${project.name}/${service.name}`,
        sessions: service.name === 'claude' ? project : null,
      },
      () => this.systemHealth.restartService(project.name, service.name)
    );
  }

  protected stopService(project: ProjectHealth, service: ServiceHealth): void {
    this.perform(
      {
        title: `Stop ${service.name} in ${project.name}?`,
        confirmLabel: `Stop ${service.name}`,
        key: `${project.name}/${service.name}`,
        sessions: service.name === 'claude' ? project : null,
      },
      () => this.systemHealth.stopService(project.name, service.name)
    );
  }

  protected startProject(project: ProjectHealth): void {
    this.perform({ key: `${project.name}/`, sessions: null }, () =>
      this.systemHealth.startProject(project.name)
    );
  }

  protected stopProject(project: ProjectHealth): void {
    this.perform(
      {
        title: `Stop project ${project.name}?`,
        confirmLabel: 'Stop project',
        key: `${project.name}/`,
        sessions: project,
      },
      () => this.systemHealth.stopProject(project.name)
    );
  }

  protected restartProject(project: ProjectHealth): void {
    this.perform(
      {
        title: `Restart project ${project.name}?`,
        confirmLabel: 'Restart project',
        key: `${project.name}/`,
        sessions: project,
      },
      () => this.systemHealth.restartProject(project.name)
    );
  }

  protected startLabel(service: ServiceHealth): string {
    return START_LABELS[service.state];
  }

  protected confirm(): void {
    const operation = this.pending();
    this.pending.set(null);
    if (operation) void operation.run();
  }

  protected cancel(): void {
    this.pending.set(null);
  }

  private perform(spec: OperationSpec, operation: () => Promise<void>): void {
    const run = () => this.execute(spec.key, operation);
    const body = spec.sessions ? confirmationBody(spec.sessions) : '';
    if (body) {
      this.pending.set({
        title: spec.title ?? '',
        confirmLabel: spec.confirmLabel ?? '',
        body,
        run,
      });
    } else {
      void run();
    }
  }

  private async execute(key: string, operation: () => Promise<void>): Promise<void> {
    this.actionError.set('');
    this.busy.update((set) => new Set(set).add(key));
    try {
      await operation();
    } catch (e: unknown) {
      this.actionError.set(e instanceof Error ? e.message : String(e));
    } finally {
      this.busy.update((set) => {
        const next = new Set(set);
        next.delete(key);
        return next;
      });
    }
  }
}

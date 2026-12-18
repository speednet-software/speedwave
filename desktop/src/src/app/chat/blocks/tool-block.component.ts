import {
  ChangeDetectionStrategy,
  ChangeDetectorRef,
  Component,
  computed,
  inject,
  input,
} from '@angular/core';
import type { NormalizedToolInput, ToolUseBlock } from '../../models/chat';
import { ToolNormalizerService } from '../../services/tool-normalizer.service';
import { DiffViewComponent } from './diff-view.component';
import { SpinIconComponent } from '../../shared/spin-icon.component';
import { taskStatusColor, taskStatusGlyph } from '../task-plan/task-status';
import {
  agentStatusColor,
  agentStatusGlyph,
  agentStatusWord,
  isStoppedResult,
  toolCountLabel,
  type AgentView,
} from '../agents/agents';
import type { WorkflowView } from '../agents/workflows';
import { toolSummary } from './tool-summary';

/** Semantic status → timeline border color class. */
const STATUS_BORDER: Readonly<Record<ToolUseBlock['status'], string>> = Object.freeze({
  running: 'border-[var(--amber)]/50',
  done: 'border-[var(--green)]/50',
  error: 'border-red-500/50',
});

/** Status → text color for the tool-name label in the header. */
const STATUS_INK: Readonly<Record<ToolUseBlock['status'], string>> = Object.freeze({
  running: 'text-[var(--amber)]',
  done: 'text-[var(--green)]',
  error: 'text-red-400',
});

/**
 * Renders a Claude tool invocation as a collapsible timeline event.
 * Body template chosen by `NormalizedToolInput.kind`; starts collapsed.
 */
@Component({
  selector: 'app-tool-block',
  imports: [DiffViewComponent, SpinIconComponent],
  changeDetection: ChangeDetectionStrategy.OnPush,
  host: { class: 'block my-2' },
  template: `
    <div
      role="region"
      [attr.aria-labelledby]="headerId"
      class="border-l-2 pl-4"
      [class]="borderClass()"
      [class.opacity-70]="isStopped()"
    >
      <button
        type="button"
        [id]="headerId"
        [attr.aria-controls]="bodyId"
        [attr.aria-expanded]="!isCollapsed()"
        class="mono flex w-full items-center gap-2 text-left text-[11px]"
        (click)="toggleCollapsed()"
      >
        <span [class]="statusInkClass()" class="inline-flex items-center gap-1.5">
          @if (displayStatus() === 'running' && !isStopped()) {
            <app-spin-icon testId="tool-status" />
          } @else {
            <span data-testid="tool-status" aria-hidden="true">{{ statusGlyph() }}</span>
          }
          @if (normalized().kind === 'agent') {
            <span
              data-testid="tool-name"
              class="rounded border border-current px-1 text-[10px] uppercase tracking-widest"
              >Agent</span
            >
          } @else {
            <span data-testid="tool-name">{{ tool().tool_name }}</span>
          }
          @if (agentType()) {
            <span data-testid="agent-type" class="text-[var(--ink-mute)]">{{ agentType() }}</span>
          }
        </span>
        @if (headerSummary()) {
          <span data-testid="tool-summary" class="truncate text-[var(--ink-dim)]">
            {{ headerSummary() }}
          </span>
        }
        @if (headerMeta()) {
          <span data-testid="tool-meta" class="ml-auto text-[var(--ink-mute)]">{{
            headerMeta()
          }}</span>
        }
      </button>

      @if (!isCollapsed()) {
        <div [id]="bodyId" data-testid="tool-body" class="mt-2">
          @switch (normalized().kind) {
            @case ('bash') {
              <pre
                data-testid="terminal-output"
                class="mono overflow-x-auto rounded border border-[var(--line)] bg-[var(--bg-1)] p-3 text-[11.5px] leading-[1.6] text-[var(--ink-dim)]"
              >
$ {{ asBash(normalized()).command }}</pre>
            }
            @case ('read') {
              <div data-testid="file-path" class="mono text-[11.5px] text-[var(--teal)]">
                {{ asRead(normalized()).file_path }}
              </div>
              @if (
                asRead(normalized()).offset !== undefined ||
                asRead(normalized()).limit !== undefined
              ) {
                <div class="mono mt-1 text-[11px] text-[var(--ink-mute)]">
                  @if (asRead(normalized()).offset !== undefined) {
                    offset {{ asRead(normalized()).offset }}
                  }
                  @if (asRead(normalized()).limit !== undefined) {
                    &nbsp;&middot; limit {{ asRead(normalized()).limit }}
                  }
                </div>
              }
            }
            @case ('edit') {
              <div data-testid="file-path" class="mono mb-2 text-[11.5px] text-[var(--teal)]">
                {{ asEdit(normalized()).file_path }}
              </div>
              <app-diff-view
                [oldString]="asEdit(normalized()).old_string"
                [newString]="asEdit(normalized()).new_string"
              />
            }
            @case ('write') {
              <div data-testid="file-path" class="mono mb-2 text-[11.5px] text-[var(--teal)]">
                {{ asWrite(normalized()).file_path }}
              </div>
              <app-diff-view [oldString]="''" [newString]="asWrite(normalized()).content" />
            }
            @case ('todo_write') {
              <ul
                data-testid="todo-list"
                class="mono list-none space-y-0.5 rounded border border-[var(--line)] bg-[var(--bg-1)] p-3 text-[12px]"
              >
                <!-- track $index: TodoWrite items have no stable id field;
                     positional tracking is fine because the tool always
                     re-renders the full list on each invocation. -->
                @for (todo of asTodoWrite(normalized()).todos; track $index) {
                  <li [class]="taskStatusColor(todo.status)">
                    {{ taskStatusGlyph(todo.status) }}
                    {{
                      todo.status === 'in_progress' && todo.activeForm
                        ? todo.activeForm
                        : todo.content
                    }}
                  </li>
                }
              </ul>
            }
            @case ('glob') {
              <div class="mono flex flex-wrap items-center gap-2 text-[11.5px]">
                <span class="text-[var(--ink-mute)]">pattern:</span>
                <span data-testid="pattern" class="text-[var(--teal)]">{{
                  asGlob(normalized()).pattern
                }}</span>
                @if (asGlob(normalized()).path) {
                  <span class="text-[var(--ink-mute)]">&middot; in</span>
                  <span class="text-[var(--teal)]">{{ asGlob(normalized()).path }}</span>
                }
              </div>
            }
            @case ('grep') {
              <div class="mono flex flex-wrap items-center gap-2 text-[11.5px]">
                <span class="text-[var(--ink-mute)]">pattern:</span>
                <span data-testid="pattern" class="text-[var(--teal)]">{{
                  asGrep(normalized()).pattern
                }}</span>
                @if (asGrep(normalized()).path) {
                  <span class="text-[var(--ink-mute)]">&middot; in</span>
                  <span class="text-[var(--teal)]">{{ asGrep(normalized()).path }}</span>
                }
                @if (asGrep(normalized()).include) {
                  <span class="text-[var(--ink-mute)]">&middot; include</span>
                  <span class="text-[var(--teal)]">{{ asGrep(normalized()).include }}</span>
                }
              </div>
            }
            @case ('web_search') {
              <div class="mono flex flex-wrap items-center gap-2 text-[11.5px]">
                <span class="text-[var(--ink-mute)]">query:</span>
                <span data-testid="query" class="text-[var(--teal)]">{{
                  asWebSearch(normalized()).query
                }}</span>
              </div>
            }
            @case ('web_fetch') {
              <div class="mono flex flex-wrap items-center gap-2 text-[11.5px]">
                <span class="text-[var(--ink-mute)]">url:</span>
                <span data-testid="url" class="text-[var(--teal)]">{{
                  asWebFetch(normalized()).url
                }}</span>
              </div>
            }
            @case ('agent') {
              <div data-testid="agent-description" class="mono text-[11.5px] text-[var(--ink-dim)]">
                {{ asAgent(normalized()).description }}
              </div>
              @if (agent(); as view) {
                <div
                  data-testid="agent-facts"
                  class="mono mt-1 flex flex-wrap items-center gap-2 text-[11px] text-[var(--ink-mute)]"
                >
                  <span data-testid="agent-status">{{ statusWord(view.status) }}</span>
                  <span data-testid="agent-tool-count">{{ toolCountLabel(view.toolCount) }}</span>
                  @if (view.background) {
                    <span data-testid="agent-background">background</span>
                  }
                </div>
                @if (view.lastActivity) {
                  <div
                    data-testid="agent-last-activity"
                    class="mono mt-1 truncate text-[11.5px] text-[var(--ink-dim)]"
                  >
                    {{ view.lastActivity }}
                  </div>
                }
              }
            }
            @case ('workflow') {
              @if (workflow(); as run) {
                <div data-testid="workflow-phases" class="mono mb-2 space-y-2 text-[11.5px]">
                  @for (phase of run.phases; track phase.index) {
                    <section data-testid="workflow-phase" [attr.data-phase]="phase.index">
                      <div data-testid="workflow-phase-title" class="text-[var(--ink-dim)]">
                        {{ phase.index }}. {{ phase.title }}
                      </div>
                      <ul class="mt-1 list-none space-y-1 pl-3">
                        @for (agent of phase.agents; track $index) {
                          <li data-testid="workflow-agent" [attr.data-status]="agent.state">
                            <div
                              class="flex items-baseline gap-2"
                              [class]="agentColor(agent.state)"
                            >
                              <span aria-hidden="true">{{ agentGlyph(agent.state) }}</span>
                              <span data-testid="workflow-agent-label" class="truncate">{{
                                agent.label
                              }}</span>
                              <span
                                data-testid="workflow-agent-meta"
                                class="ml-auto shrink-0 text-[var(--ink-mute)]"
                                >{{ statusWord(agent.state) }} ·
                                {{ toolCountLabel(agent.toolCount) }} · {{ agent.duration }}</span
                              >
                            </div>
                            @if (agent.lastTool) {
                              <div
                                data-testid="workflow-agent-tool"
                                class="truncate pl-4 text-[var(--ink-mute)]"
                              >
                                {{ agent.lastTool }}
                              </div>
                            }
                            @if (agent.result) {
                              <div
                                data-testid="workflow-agent-result"
                                class="truncate pl-4 text-[var(--ink-dim)]"
                              >
                                {{ agent.result }}
                              </div>
                            }
                          </li>
                        }
                      </ul>
                    </section>
                  }
                </div>
              }
              @if (asWorkflow(normalized()).description) {
                <div
                  data-testid="workflow-description"
                  class="mono text-[11.5px] text-[var(--ink-dim)]"
                >
                  {{ asWorkflow(normalized()).description }}
                </div>
              }
              @if (asWorkflow(normalized()).args.length > 0) {
                <ul class="mono mt-1 list-none space-y-0.5 text-[11.5px]">
                  @for (arg of asWorkflow(normalized()).args; track arg.key) {
                    <li data-testid="workflow-arg">
                      <span class="text-[var(--ink-mute)]">{{ arg.key }}:</span>
                      {{ ' ' }}<span class="text-[var(--teal)]">{{ arg.value }}</span>
                    </li>
                  }
                </ul>
              }
              @if (asWorkflow(normalized()).scriptPath) {
                <div data-testid="workflow-script-path" class="mono mt-1 text-[11.5px]">
                  <span class="text-[var(--ink-mute)]">script:</span>
                  <span class="text-[var(--teal)]">{{ asWorkflow(normalized()).scriptPath }}</span>
                </div>
              }
              @if (asWorkflow(normalized()).resumeFromRunId) {
                <div data-testid="workflow-resume" class="mono mt-1 text-[11.5px]">
                  <span class="text-[var(--ink-mute)]">resume from:</span>
                  <span class="text-[var(--teal)]">{{
                    asWorkflow(normalized()).resumeFromRunId
                  }}</span>
                </div>
              }
              @if (asWorkflow(normalized()).script) {
                <details data-testid="workflow-script" class="mt-2">
                  <summary class="mono cursor-pointer text-[11px] text-[var(--ink-mute)]">
                    script
                  </summary>
                  <pre
                    class="mono mt-1 overflow-x-auto rounded border border-[var(--line)] bg-[var(--bg-1)] p-3 text-[11.5px] leading-[1.5] text-[var(--ink-dim)]"
                    >{{ asWorkflow(normalized()).script }}</pre>
                </details>
              }
            }
            @case ('task_create') {
              <div data-testid="task-description" class="mono text-[11.5px] text-[var(--ink-dim)]">
                {{ asTaskCreate(normalized()).description }}
              </div>
            }
            @case ('task_update') {}
            @case ('task_list') {}
            @case ('task_get') {}
            @default {
              <pre
                data-testid="code-block"
                class="mono overflow-x-auto rounded border border-[var(--line)] bg-[var(--bg-1)] p-3 text-[11.5px] leading-[1.5] text-[var(--ink-dim)]"
                >{{ asGeneric(normalized()).raw_json }}</pre>
            }
          }
          @if (hasResult()) {
            <div
              data-testid="tool-result"
              class="mt-2"
              [attr.data-error]="resultIsError() ? 'true' : null"
            >
              <div
                data-testid="result-label"
                class="mono mb-1 text-[10px] uppercase tracking-widest"
                [class.text-red-400]="resultIsError()"
                [class.text-[var(--ink-mute)]]="!resultIsError()"
              >
                {{ resultIsError() ? 'Error' : 'Result' }}
              </div>
              <pre
                data-testid="result-content"
                data-find-scope
                class="mono max-h-[300px] overflow-x-auto overflow-y-auto rounded border p-3 text-[11.5px] leading-[1.6]"
                [class]="resultPaneClass()"
                >{{ resultText() }}</pre>
            </div>
          }
        </div>
      }
    </div>
  `,
})
export class ToolBlockComponent {
  readonly tool = input.required<ToolUseBlock>();
  readonly agent = input<AgentView | null>(null);
  readonly workflow = input<WorkflowView | null>(null);
  readonly collapsedDefault = input(true);

  private readonly normalizer = inject(ToolNormalizerService);
  private readonly cdr = inject(ChangeDetectorRef);

  /** Deterministic counter for ARIA id pairing; avoids DOM collisions without Math.random. */
  private static nextInstance = 0;
  private readonly instanceId = ++ToolBlockComponent.nextInstance;
  readonly headerId = `tool-block-header-${this.instanceId}`;
  readonly bodyId = `tool-block-body-${this.instanceId}`;

  /** User-toggle state keyed by tool_id; survives status transitions. */
  private readonly overrides: Record<string, boolean> = {};

  /** Name + input compared by value, so a rebuilt-but-equal block does not re-normalize. */
  private readonly inputKey = computed(
    () => [this.tool().tool_name, this.tool().input_json] as const,
    { equal: (a, b) => a[0] === b[0] && a[1] === b[1] }
  );

  /** Returns the normalized tool input — recomputes only when name or input_json changes. */
  readonly normalized = computed<NormalizedToolInput>(() => {
    const [toolName, inputJson] = this.inputKey();
    return this.normalizer.normalize(toolName, inputJson);
  });

  /** Whether this tool's body is currently hidden. */
  isCollapsed(): boolean {
    const t = this.tool();
    const override = this.overrides[t.tool_id];
    if (override !== undefined) {
      return override;
    }
    if (!this.collapsedDefault()) return false;
    return this.workflow()?.status !== 'running';
  }

  /** Toggles this tool's collapsed state; the override survives status changes. */
  toggleCollapsed(): void {
    const next = !this.isCollapsed();
    this.overrides[this.tool().tool_id] = next;
    this.cdr.markForCheck();
  }

  private readonly taskState = computed(() => this.agent()?.status ?? this.workflow()?.status);

  readonly displayStatus = computed<ToolUseBlock['status']>(() => {
    const state = this.taskState();
    if (state === undefined) return this.tool().status;
    switch (state) {
      case 'running':
        return 'running';
      case 'completed':
        return 'done';
      case 'error':
      case 'stopped':
        return 'error';
    }
  });

  readonly agentType = computed<string>(() => {
    const n = this.normalized();
    return n.kind === 'agent' ? (n.subagent_type ?? '') : '';
  });

  /** Tailwind border-color class for the timeline left rail, keyed by tool status. */
  readonly borderClass = computed<string>(() => {
    if (this.isStopped()) return 'border-[var(--ink-mute)]/50';
    return STATUS_BORDER[this.displayStatus()];
  });

  /** Tailwind text-color class for the status glyph + tool name in the header. */
  readonly statusInkClass = computed<string>(() => {
    if (this.isStopped()) return 'text-[var(--ink-mute)]';
    return STATUS_INK[this.displayStatus()];
  });

  /** A tool is "stopped" when its error result mentions a user cancel (opacity cue). */
  readonly isStopped = computed<boolean>(() => {
    const state = this.taskState();
    if (state !== undefined) return state === 'stopped';
    const t = this.tool();
    return t.status === 'error' && isStoppedResult(t.result);
  });

  /** Header glyph for non-running statuses; the running variant is an inline spin SVG in the template, so this computed never returns a placeholder for it. */
  readonly statusGlyph = computed<string>(() => {
    if (this.isStopped()) {
      return '⊘';
    }
    switch (this.displayStatus()) {
      case 'running':
        return '';
      case 'done':
        return '✓';
      case 'error':
        return '✗';
    }
  });

  /** Returns a one-line human summary shown inline after the tool name. */
  readonly headerSummary = computed<string>(() => toolSummary(this.normalized()));

  /** Returns right-aligned metadata shown on the header (running, stopped). */
  readonly headerMeta = computed<string>(() => {
    const view = this.agent();
    if (view) {
      return `${toolCountLabel(view.toolCount)} · ${agentStatusWord(view.status)}`;
    }
    const workflow = this.workflow();
    if (workflow) {
      return [workflow.phaseCounter, agentStatusWord(workflow.status)].filter(Boolean).join(' · ');
    }
    if (this.tool().status === 'running') {
      return 'running';
    }
    if (this.isStopped()) {
      return 'stopped';
    }
    return '';
  });

  private readonly resultView = computed<{ text: string; isError: boolean } | null>(() => {
    const view = this.agent();
    if (view) {
      return view.status === 'running' || !view.result
        ? null
        : { text: view.result, isError: view.status === 'error' };
    }
    const t = this.tool();
    if (t.status === 'running' || t.result.length === 0) return null;
    return { text: t.result, isError: t.status === 'error' && t.result_is_error === true };
  });

  /** True when the tool has finished AND emitted a non-empty result string. */
  readonly hasResult = computed<boolean>(() => this.resultView() !== null);

  /** True when the tool ended in error and the runtime flagged the result as an error payload. */
  readonly resultIsError = computed<boolean>(() => this.resultView()?.isError === true);

  /** Text shown in the result pane — blank while running so we don't echo a stale value. */
  readonly resultText = computed<string>(() => this.resultView()?.text ?? '');

  /** Tailwind classes for the result pane — swap border/bg/text on error without slash-class bindings. */
  readonly resultPaneClass = computed<string>(() =>
    this.resultIsError()
      ? 'border-red-500/20 bg-red-500/5 text-red-300'
      : 'border-[var(--line)] bg-[var(--bg-1)] text-[var(--ink-dim)]'
  );

  protected readonly taskStatusGlyph = taskStatusGlyph;
  protected readonly taskStatusColor = taskStatusColor;
  protected readonly statusWord = agentStatusWord;
  protected readonly agentGlyph = agentStatusGlyph;
  protected readonly agentColor = agentStatusColor;
  protected readonly toolCountLabel = toolCountLabel;

  /**
   * Narrows the normalized input to the bash variant for template usage.
   * @param n - Normalized input to narrow.
   */
  asBash(n: NormalizedToolInput): Extract<NormalizedToolInput, { kind: 'bash' }> {
    return n as Extract<NormalizedToolInput, { kind: 'bash' }>;
  }

  /**
   * Narrows the normalized input to the read variant for template usage.
   * @param n - Normalized input to narrow.
   */
  asRead(n: NormalizedToolInput): Extract<NormalizedToolInput, { kind: 'read' }> {
    return n as Extract<NormalizedToolInput, { kind: 'read' }>;
  }

  /**
   * Narrows the normalized input to the write variant for template usage.
   * @param n - Normalized input to narrow.
   */
  asWrite(n: NormalizedToolInput): Extract<NormalizedToolInput, { kind: 'write' }> {
    return n as Extract<NormalizedToolInput, { kind: 'write' }>;
  }

  /**
   * Narrows the normalized input to the edit variant for template usage.
   * @param n - Normalized input to narrow.
   */
  asEdit(n: NormalizedToolInput): Extract<NormalizedToolInput, { kind: 'edit' }> {
    return n as Extract<NormalizedToolInput, { kind: 'edit' }>;
  }

  /**
   * Narrows the normalized input to the glob variant for template usage.
   * @param n - Normalized input to narrow.
   */
  asGlob(n: NormalizedToolInput): Extract<NormalizedToolInput, { kind: 'glob' }> {
    return n as Extract<NormalizedToolInput, { kind: 'glob' }>;
  }

  /**
   * Narrows the normalized input to the grep variant for template usage.
   * @param n - Normalized input to narrow.
   */
  asGrep(n: NormalizedToolInput): Extract<NormalizedToolInput, { kind: 'grep' }> {
    return n as Extract<NormalizedToolInput, { kind: 'grep' }>;
  }

  /**
   * Narrows the normalized input to the web_search variant for template usage.
   * @param n - Normalized input to narrow.
   */
  asWebSearch(n: NormalizedToolInput): Extract<NormalizedToolInput, { kind: 'web_search' }> {
    return n as Extract<NormalizedToolInput, { kind: 'web_search' }>;
  }

  /**
   * Narrows the normalized input to the web_fetch variant for template usage.
   * @param n - Normalized input to narrow.
   */
  asWebFetch(n: NormalizedToolInput): Extract<NormalizedToolInput, { kind: 'web_fetch' }> {
    return n as Extract<NormalizedToolInput, { kind: 'web_fetch' }>;
  }

  /**
   * Narrows the normalized input to the agent variant for template usage.
   * @param n - Normalized input to narrow.
   */
  asAgent(n: NormalizedToolInput): Extract<NormalizedToolInput, { kind: 'agent' }> {
    return n as Extract<NormalizedToolInput, { kind: 'agent' }>;
  }

  /**
   * Narrows the normalized input to the workflow variant for template usage.
   * @param n - Normalized input to narrow.
   */
  asWorkflow(n: NormalizedToolInput): Extract<NormalizedToolInput, { kind: 'workflow' }> {
    return n as Extract<NormalizedToolInput, { kind: 'workflow' }>;
  }

  /**
   * Narrows the normalized input to the todo_write variant for template usage.
   * @param n - Normalized input to narrow.
   */
  asTodoWrite(n: NormalizedToolInput): Extract<NormalizedToolInput, { kind: 'todo_write' }> {
    return n as Extract<NormalizedToolInput, { kind: 'todo_write' }>;
  }

  /**
   * Narrows the normalized input to the task_create variant for template usage.
   * @param n - Normalized input to narrow.
   */
  asTaskCreate(n: NormalizedToolInput): Extract<NormalizedToolInput, { kind: 'task_create' }> {
    return n as Extract<NormalizedToolInput, { kind: 'task_create' }>;
  }

  /**
   * Narrows the normalized input to the generic fallback variant for template usage.
   * @param n - Normalized input to narrow.
   */
  asGeneric(n: NormalizedToolInput): Extract<NormalizedToolInput, { kind: 'generic' }> {
    return n as Extract<NormalizedToolInput, { kind: 'generic' }>;
  }
}

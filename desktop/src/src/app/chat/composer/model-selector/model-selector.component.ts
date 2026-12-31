import {
  ChangeDetectionStrategy,
  Component,
  computed,
  effect,
  inject,
  input,
  output,
  signal,
  untracked,
} from '@angular/core';
import { FormsModule } from '@angular/forms';
import { TooltipDirective } from '../../../shared/tooltip.directive';
import { TauriService } from '../../../services/tauri.service';
import {
  getActiveProviderSummary,
  getEffortPin,
  getModelHint,
} from '../../../services/tauri-commands.generated';
import { AnthropicModelsService } from '../../../services/anthropic-models.service';
import { ClaudeControlService } from '../../../services/claude-control.service';
import { HarnessService } from '../../../services/harness.service';
import { DEFAULT_ALIAS, ModelPickerService } from '../../../services/model-picker.service';
import { DiscoveredModelsService } from '../../../services/discovered-models.service';
import { LoggerService } from '../../../services/logger.service';
import type { ActiveProviderSummary, AnthropicModel, DiscoveredModel } from '../../../models/llm';
import { isAnthropicKind } from '../../../models/llm';
import type { ModelPicker, ModelPickerRow } from '../../../models/model-picker';
import {
  modelLabel,
  type ChatPair,
  type ConfigurationKind,
  type ModelChoice,
} from '../../../models/llm-configuration';
import { normalizeObserved, wireModelId } from './wire-model-id';
import { EffortSliderComponent, capitalizeLevel } from './effort-slider.component';
import { SpinIconComponent } from '../../../shared/spin-icon.component';

const MODEL_LIST_UNAVAILABLE = 'Model list unavailable.';
const LOAD_FAILED = 'Failed to load models.';

interface ModelOption {
  id: string;
  label: string;
  wireId: string;
  isDefault: boolean;
  contextTokens: number | null;
  description: string | null;
  requiresUsageCredits: boolean;
  promptPrice?: number;
  completionPrice?: number;
}

interface DiscoveryTarget {
  provider: string;
  baseUrl: string;
}

/** The single event this component emits on any selection (Task 16 contract). */
export interface ModelSelection {
  catalogId: string;
  wireId: string;
  harness: string;
  providerId: string;
  kind: ConfigurationKind;
  isDefault: boolean;
  contextTokens: number | null;
}

/**
 * Clickable model badge opening a searchable combobox sourced per provider kind. Emits one
 * `modelSelected` event per pick; `ChatStateService.applyModelSelection` decides what it does.
 */
@Component({
  selector: 'app-model-selector',
  imports: [FormsModule, TooltipDirective, EffortSliderComponent, SpinIconComponent],
  changeDetection: ChangeDetectionStrategy.OnPush,
  host: { '(document:keydown.escape)': 'onEscape()' },
  template: `
    <div class="relative inline-flex items-center gap-2">
      <button
        type="button"
        data-testid="composer-model-badge"
        class="hidden text-[var(--teal)] hover:underline md:inline disabled:cursor-not-allowed disabled:opacity-50 disabled:no-underline"
        [disabled]="streaming() || pickerPending()"
        [attr.title]="badgeTitle()"
        (click)="openCombobox()"
      >
        {{ displayModelLabel() }}
        @if (configurationName()) {
          <span class="text-[var(--ink-mute)]" data-testid="composer-model-configuration">
            · {{ configurationName() }}</span
          >
        }
      </button>
      @if (showEffortSegment()) {
        <button
          type="button"
          data-testid="effort-segment"
          class="hidden text-[var(--ink-mute)] hover:text-[var(--ink)] hover:underline md:inline"
          appTooltip="Reasoning effort - saved for this project's sessions"
          placement="top"
          (click)="toggleEffortPopover()"
        >
          {{ effortSegmentLabel() }}
        </button>
      }
      @if (modelError()) {
        <span data-testid="model-selection-error" role="alert" class="ml-2 text-red-300">{{
          modelError()
        }}</span>
      }
      @if (open()) {
        <button
          type="button"
          data-testid="model-selector-backdrop"
          aria-label="Close model list"
          tabindex="-1"
          class="fixed inset-0 z-30 cursor-default"
          (click)="open.set(false)"
        ></button>
        <div
          class="absolute bottom-full right-0 z-40 mb-2 w-80 overflow-hidden rounded border border-[var(--line-strong)] bg-[var(--bg-1)] shadow-[0_16px_40px_rgba(0,0,0,0.5)]"
          role="dialog"
        >
          <div class="flex items-center gap-2 border-b border-[var(--line)] px-3 py-2">
            <input
              data-testid="model-selector-search"
              type="text"
              class="mono w-full bg-transparent text-[12px] text-[var(--ink)] placeholder-[var(--ink-mute)] focus:outline-none"
              [ngModel]="query()"
              (ngModelChange)="onQueryChange($event)"
              placeholder="Search models..."
            />
            <button
              type="button"
              aria-label="Close model list"
              class="text-[var(--ink-mute)] hover:text-[var(--ink)]"
              (click)="open.set(false)"
            >
              &#x2715;
            </button>
          </div>
          @if (stale()) {
            <div
              data-testid="model-selector-stale"
              class="mono flex items-center gap-2 border-b border-[var(--line)] px-3 py-2 text-[11px] text-[var(--ink-mute)]"
            >
              <span>Could not refresh. Showing the last known list.</span>
              <button
                type="button"
                data-testid="model-selector-retry"
                class="hover-bg rounded border border-[var(--line-strong)] px-2 py-0.5 text-[10px] text-[var(--ink)]"
                (click)="fetchOptions(true)"
              >
                Retry
              </button>
            </div>
          }
          <div class="max-h-72 overflow-y-auto py-1">
            @if (listLoading()) {
              <div
                data-testid="model-selector-loading"
                class="mono flex items-center gap-2 px-3 py-2 text-[11px] text-[var(--ink-mute)]"
              >
                <app-spin-icon testId="model-selector-spinner" class="h-3 w-3" />
                Loading models...
              </div>
            } @else if (listError()) {
              <div
                data-testid="model-selector-error"
                class="mono flex items-center gap-2 px-3 py-2 text-[11px] text-[var(--ink-mute)]"
              >
                {{ listError() }}
                <button
                  type="button"
                  data-testid="model-selector-retry"
                  class="hover-bg rounded border border-[var(--line-strong)] px-2 py-0.5 text-[10px] text-[var(--ink)]"
                  (click)="fetchOptions(true)"
                >
                  Retry
                </button>
              </div>
            } @else {
              @for (opt of filteredOptions(); track opt.id) {
                <button
                  type="button"
                  [attr.data-testid]="'model-selector-option-' + opt.id"
                  class="mono hover-bg flex w-full items-center justify-between gap-3 px-3 py-1.5 text-left text-[11px] text-[var(--ink)] disabled:cursor-not-allowed disabled:text-[var(--ink-mute)]"
                  [disabled]="unavailableReason(opt) !== null"
                  [attr.aria-current]="opt.id === activeOptionId() ? 'true' : null"
                  (click)="select(opt)"
                >
                  <span class="flex min-w-0 items-start gap-2">
                    @if (isAnthropic()) {
                      <span class="inline-block w-3 shrink-0 text-[var(--teal)]" aria-hidden="true">
                        @if (opt.id === activeOptionId()) {
                          <span data-testid="model-selector-active-mark">&#x2713;</span>
                        }
                      </span>
                    }
                    <span class="flex min-w-0 flex-col gap-0.5">
                      <span class="flex items-center gap-2">
                        <span>{{ opt.label }}</span>
                        @if (opt.isDefault) {
                          <span
                            data-testid="model-selector-default-badge"
                            class="rounded border border-[var(--line-strong)] px-1 text-[9px] uppercase tracking-wide text-[var(--ink-mute)]"
                            >Default</span
                          >
                        }
                        @if (opt.requiresUsageCredits) {
                          <span
                            data-testid="model-selector-usage-credits-badge"
                            class="rounded border border-amber-500/60 px-1 text-[9px] uppercase tracking-wide text-amber-300"
                            >Usage credits</span
                          >
                        }
                      </span>
                      @if (opt.description) {
                        <span
                          [attr.data-testid]="'model-selector-description-' + opt.id"
                          class="whitespace-normal text-[10px] leading-tight text-[var(--ink-mute)]"
                          >{{ opt.description }}</span
                        >
                      }
                      @if (unavailableReason(opt); as reason) {
                        <span class="whitespace-normal text-[10px] leading-tight">{{
                          reason
                        }}</span>
                      }
                    </span>
                  </span>
                  <span class="flex shrink-0 items-center gap-3 text-[var(--ink-mute)]">
                    @if (opt.promptPrice !== undefined) {
                      <span>\${{ opt.promptPrice }}/\${{ opt.completionPrice }}</span>
                    }
                    @if (configurationName()) {
                      <span>{{ configurationName() }}</span>
                    }
                  </span>
                </button>
              }
            }
            @if (otherChoices().length > 0) {
              <div
                data-testid="model-selector-other"
                class="mono border-t border-[var(--line)] px-3 pb-1 pt-2 text-[10px] uppercase tracking-widest text-[var(--ink-mute)]"
              >
                Other configurations
              </div>
              @for (choice of otherChoices(); track choice.configuration_id + '|' + choice.model) {
                <button
                  type="button"
                  [attr.data-testid]="
                    'model-selector-pair-' + choice.configuration_id + '-' + (choice.model ?? '')
                  "
                  class="mono hover-bg flex w-full items-center justify-between gap-3 px-3 py-1.5 text-left text-[11px] text-[var(--ink)] disabled:cursor-not-allowed disabled:text-[var(--ink-mute)]"
                  [disabled]="choice.unavailable !== null"
                  (click)="selectPair(choice)"
                >
                  <span class="flex min-w-0 flex-col gap-0.5">
                    <span>{{ modelLabel(choice) }}</span>
                    @if (choice.unavailable) {
                      <span class="whitespace-normal text-[10px] leading-tight">{{
                        choice.unavailable.reason
                      }}</span>
                    }
                  </span>
                  <span class="shrink-0 text-[var(--ink-mute)]">{{
                    choice.configuration_name
                  }}</span>
                </button>
              }
            }
          </div>
        </div>
      }
      @if (effortOpen() && showEffortSegment()) {
        <button
          type="button"
          data-testid="effort-popover-backdrop"
          aria-label="Close effort popover"
          tabindex="-1"
          class="fixed inset-0 z-30 cursor-default"
          (click)="effortOpen.set(false)"
        ></button>
        <div
          data-testid="effort-popover"
          class="absolute bottom-full right-0 z-40 mb-2 overflow-hidden rounded border border-[var(--line-strong)] bg-[var(--bg-1)] shadow-[0_16px_40px_rgba(0,0,0,0.5)]"
          role="dialog"
        >
          <app-effort-slider
            [stops]="effortStops()"
            [activeLevel]="effectiveEffortLevel() ?? ''"
            [pinned]="currentEffortPin() !== null"
            (levelSelected)="onEffortSliderSelect($event)"
          />
        </div>
      }
    </div>
  `,
})
export class ModelSelectorComponent {
  private readonly tauri = inject(TauriService);
  private readonly anthropicModels = inject(AnthropicModelsService);
  private readonly control = inject(ClaudeControlService);
  private readonly harness = inject(HarnessService);
  private readonly picker = inject(ModelPickerService);
  private readonly discovered = inject(DiscoveredModelsService);
  private readonly log = inject(LoggerService);
  protected readonly modelLabel = modelLabel;

  readonly projectId = input.required<string>();
  readonly streaming = input(false);

  readonly modelError = input('');

  readonly sessionModel = input('');

  readonly pickedModel = input('');

  readonly tabId = input('');

  readonly pair = input<ChatPair | null>(null);

  readonly sessionAwaited = input(false);

  readonly ownChoices = input<ModelChoice[]>([]);

  readonly otherChoices = input<ModelChoice[]>([]);

  readonly modelSelected = output<ModelSelection>();

  readonly pairSelected = output<ModelChoice>();

  readonly effortSelected = output<string>();

  readonly open = signal(false);
  readonly query = signal('');
  readonly loading = signal(false);
  readonly error = signal('');
  protected readonly stale = signal(false);
  private readonly canonicalOrder = signal<string[]>([]);

  private optionsFetch: Promise<void> = Promise.resolve();

  private fetchGeneration = 0;

  private probedKey = '';

  protected readonly currentEffortPin = signal<string | null>(null);
  protected readonly effortOpen = signal(false);

  private readonly modelHint = signal('');

  protected readonly configurationName = computed(() => this.pair()?.configuration?.name ?? '');

  private readonly configurationId = computed(() => this.pair()?.configuration_id ?? '');

  private readonly kind = computed(() => this.pair()?.configuration?.kind ?? null);

  protected readonly isAnthropic = computed(() => {
    const kind = this.kind();
    return kind !== null && isAnthropicKind(kind) && this.harness.reports('control_channel');
  });

  private readonly providerKnown = computed(() => this.kind() !== null);

  private readonly needsModelHint = computed(() => {
    const pair = this.pair();
    return this.isAnthropic() && pair?.model === null && !pair.of_session;
  });

  protected readonly pickerPending = computed(
    () => this.isAnthropic() && this.control.sessionInfoState(this.tabId()).state === 'pending'
  );

  protected readonly awaitingSession = computed(() => this.isAnthropic() && this.sessionAwaited());

  private readonly options = computed<ModelOption[]>(() => {
    const projectId = this.projectId();
    if (!this.isAnthropic()) {
      const target = this.discoveryTarget();
      const held = target && this.discovered.cached(projectId, target.provider, target.baseUrl);
      return held ? this.discoveredOptionsFrom(held) : [];
    }
    const held = this.picker.picker(projectId, this.configurationId());
    return held ? this.anthropicOptionsFrom(held, projectId) : [];
  });

  private readonly discoveryTarget = computed<DiscoveryTarget | null>(() => {
    const configuration = this.pair()?.configuration;
    let target: DiscoveryTarget | null = null;
    if (configuration?.kind === 'open_router') target = { provider: 'openrouter', baseUrl: '' };
    else if (configuration?.kind === 'local' && configuration.base_url)
      target = { provider: 'local', baseUrl: configuration.base_url };
    return target;
  });

  protected readonly listLoading = computed(
    () =>
      this.loading() ||
      ((this.pickerPending() || this.awaitingSession()) && this.options().length === 0)
  );

  protected readonly listError = computed(() => (this.options().length === 0 ? this.error() : ''));

  protected readonly badgeTitle = computed<string>(() => {
    if (this.streaming()) return 'Model locked while a turn is streaming';
    return this.pickerPending() ? 'Loading models...' : 'Change model';
  });

  protected readonly activeOptionId = computed<string | null>(() => this.activeRow()?.id ?? null);

  private readonly activeRow = computed<ModelPickerRow | null>(() =>
    this.isAnthropic()
      ? this.picker.rowFor(this.projectId(), this.configurationId(), this.displayModel())
      : null
  );

  private readonly currentModelEntry = computed<AnthropicModel | null>(() =>
    this.isAnthropic()
      ? this.anthropicModels.entryFor(this.activeOptionId() ?? this.displayModel())
      : null
  );

  protected readonly effortStops = computed<string[]>(() => {
    if (!this.providerKnown()) return [];
    if (!this.isAnthropic()) return this.canonicalOrder();
    const listed = this.activeRow()?.effort_levels ?? this.currentModelEntry()?.effort_levels;
    if (listed) return listed;
    const held = this.picker.picker(this.projectId(), this.configurationId());
    return held ? this.canonicalOrder() : [];
  });

  private readonly catalogDefaultEffort = computed<string | null>(() => {
    const row = this.activeRow();
    return row ? row.default_effort : (this.currentModelEntry()?.default_effort ?? null);
  });

  protected readonly showEffortSegment = computed(() => this.effortStops().length > 0);

  protected readonly effectiveEffortLevel = computed<string | null>(() => {
    const stops = this.effortStops();
    if (stops.length === 0) return null;
    const pin = this.currentEffortPin();
    if (!pin) return this.catalogDefaultEffort();
    if (stops.includes(pin)) return pin;
    const order = this.canonicalOrder();
    const idx = order.indexOf(pin);
    if (idx === -1) return this.catalogDefaultEffort() ?? stops[0];
    for (let i = idx - 1; i >= 0; i--) {
      if (stops.includes(order[i])) return order[i];
    }
    return stops[0];
  });

  protected readonly effortSegmentLabel = computed<string>(() => {
    if (this.currentEffortPin() === null) return 'Default';
    const level = this.effectiveEffortLevel();
    return level ? capitalizeLevel(level) : 'Default';
  });

  protected readonly displayModelLabel = computed<string>(() =>
    this.picker.label(this.activeOptionId() ?? this.displayModel(), this.projectId())
  );

  private lastSessionModel = '';

  private lastModelError = '';

  /** Loads what the badge, the list and the effort slider show for the pair of the tab. */
  constructor() {
    effect(() => {
      const id = this.projectId();
      if (id) void this.loadEffortOrder(id);
    });
    effect(() => {
      this.tabId();
      this.kind();
      this.configurationId();
      untracked(() => {
        if (this.open()) this.optionsFetch = this.fetchOptions();
      });
    });
    effect(() => {
      const id = this.projectId();
      this.modelHint.set('');
      if (this.needsModelHint() && id) void this.loadModelHint(id);
    });
    effect(() => {
      const id = this.projectId();
      if (this.providerKnown() && id) void this.loadEffortState(id);
    });
    effect(() => {
      const id = this.projectId();
      if (this.isAnthropic() && id) void this.anthropicModels.list();
    });
    effect(() => {
      const id = this.projectId();
      const tabId = this.tabId();
      if (this.isAnthropic() && id) void this.control.refreshSessionInfo(id, tabId);
    });
    effect(() => {
      const id = this.projectId();
      const tabId = this.tabId();
      if (!this.isAnthropic() || !id) return;
      if (this.control.sessionInfoState(tabId).state !== 'pending') {
        void this.picker.refresh(id, this.configurationId(), tabId);
      }
    });
    effect(() => {
      const live = this.sessionModel();
      const changed = live !== '' && live !== this.lastSessionModel;
      this.lastSessionModel = live;
      const id = this.projectId();
      if (changed && this.providerKnown() && id) void this.loadEffortState(id);
    });
    effect(() => {
      this.projectId();
      this.showEffortSegment();
      untracked(() => this.effortOpen.set(false));
    });
    effect(() => {
      const err = this.modelError();
      const changed = err !== '' && err !== this.lastModelError;
      this.lastModelError = err;
      const id = this.projectId();
      if (changed && this.providerKnown() && id) void this.loadEffortState(id);
    });
  }

  readonly displayModel = computed<string>(() => {
    const picked = this.pickedModel();
    if (picked) return picked;
    const known = this.sessionModel() || this.pair()?.model || this.modelHint();
    return known ? normalizeObserved(known, this.configurationId()) : DEFAULT_ALIAS;
  });

  readonly filteredOptions = computed<ModelOption[]>(() => {
    const q = this.query().trim().toLowerCase();
    const all = this.options();
    if (!q) return all;
    return all.filter(
      (o) =>
        o.id.toLowerCase().includes(q) ||
        o.label.toLowerCase().includes(q) ||
        o.description?.toLowerCase().includes(q)
    );
  });

  /** Opens the combobox and starts loading its options. */
  openCombobox(): void {
    if (this.streaming()) return;
    this.effortOpen.set(false);
    this.query.set('');
    this.open.set(true);
    this.optionsFetch = this.fetchOptions();
  }

  /** Resolves once the current option fetch settles (test synchronization). */
  whenOptionsSettled(): Promise<void> {
    return this.optionsFetch;
  }

  protected onEscape(): void {
    if (this.open()) this.open.set(false);
    if (this.effortOpen()) this.effortOpen.set(false);
  }

  /**
   * Updates the search query the combobox filters on.
   * @param value - New search text from the input.
   */
  onQueryChange(value: string): void {
    this.query.set(value);
  }

  private anthropicOptionsFrom(picker: ModelPicker, projectId: string): ModelOption[] {
    return picker.rows.map((row) => ({
      id: row.id,
      label: this.picker.label(row.id, projectId),
      wireId: row.wire_id,
      isDefault: row.is_default,
      contextTokens: null,
      description: row.description,
      requiresUsageCredits: row.requires_usage_credits,
    }));
  }

  private discoveredOptionsFrom(models: DiscoveredModel[]): ModelOption[] {
    return models.map((m) => ({
      id: m.id,
      label: m.id,
      wireId: m.id,
      isDefault: false,
      contextTokens: m.context_tokens ?? null,
      description: null,
      requiresUsageCredits: false,
    }));
  }

  /**
   * Fetches the option list of the tab's configuration.
   * @param force - Re-issue the discovery probe (or re-read the session info) even when held.
   */
  async fetchOptions(force = false): Promise<void> {
    const kind = this.kind();
    if (!kind) return;
    const generation = ++this.fetchGeneration;
    const latest = (): boolean => generation === this.fetchGeneration;
    this.loading.set(true);
    this.error.set('');
    this.stale.set(false);
    try {
      const projectId = this.projectId();
      if (isAnthropicKind(kind)) {
        const tabId = this.tabId();
        if (force) await this.control.refreshSessionInfo(projectId, tabId);
        await this.anthropicModels.list();
        const picker = await this.picker.refresh(projectId, this.configurationId(), tabId);
        if (!latest()) return;
        if (!picker) {
          this.error.set(MODEL_LIST_UNAVAILABLE);
          return;
        }
      } else {
        const target = this.discoveryTarget();
        if (!target) throw new Error('the configuration has no models to list');
        const { provider, baseUrl } = target;
        const key = `${projectId}|${provider}|${baseUrl}`;
        const held = this.discovered.cached(projectId, provider, baseUrl);
        if (force || this.probedKey !== key || !held) {
          const res = await this.discovered.refresh(projectId, provider, baseUrl);
          if (!latest()) return;
          if (!res) {
            this.error.set(LOAD_FAILED);
            return;
          }
          if (res.fresh) this.probedKey = key;
          this.stale.set(!res.fresh);
        }
      }
      if (this.options().length === 0) this.error.set('No models available.');
    } catch (e: unknown) {
      const msg = e instanceof Error ? e.message : String(e);
      this.log.warn(`model-selector: fetch failed: ${msg}`);
      if (latest()) this.error.set(LOAD_FAILED);
    } finally {
      if (latest()) this.loading.set(false);
    }
  }

  /**
   * Emits the single `modelSelected` event for a picked option and closes.
   * @param opt - The chosen combobox row.
   */
  select(opt: ModelOption): void {
    const pair = this.pair();
    const kind = this.kind();
    if (
      pair &&
      kind &&
      (!opt.requiresUsageCredits ||
        confirm(
          `${opt.label} requires usage credits for this account. Speedwave runs ${this.harness.name()} non-interactively, so Anthropic may charge those credits without another prompt. Continue?`
        ))
    ) {
      const wireId = isAnthropicKind(kind)
        ? opt.wireId
        : wireModelId(kind, pair.configuration_id, opt.id);
      this.modelSelected.emit({
        catalogId: opt.id,
        wireId,
        harness: pair.harness,
        providerId: pair.configuration_id,
        kind,
        isDefault: opt.isDefault,
        contextTokens: opt.contextTokens,
      });
      this.open.set(false);
    }
  }

  protected unavailableReason(opt: ModelOption): string | null {
    const choices = this.ownChoices();
    const listed = choices.find((choice) => choice.model === opt.id);
    const ofAll = choices.every((choice) => choice.unavailable) ? choices[0] : undefined;
    return (listed ?? ofAll)?.unavailable?.reason ?? null;
  }

  protected selectPair(choice: ModelChoice): void {
    this.pairSelected.emit(choice);
    this.open.set(false);
  }

  private async loadEffortOrder(projectId: string): Promise<void> {
    try {
      const summary = await getActiveProviderSummary<ActiveProviderSummary>(this.tauri, {
        project: projectId,
      });
      this.canonicalOrder.set(summary.effort_levels);
    } catch (e: unknown) {
      const msg = e instanceof Error ? e.message : String(e);
      this.log.warn(`model-selector: get_active_provider_summary failed: ${msg}`);
    }
  }

  private async loadModelHint(projectId: string): Promise<void> {
    try {
      const hint = await getModelHint<string | null>(this.tauri, { projectId });
      if (this.projectId() !== projectId) return;
      this.modelHint.set(hint ?? '');
    } catch (e: unknown) {
      const msg = e instanceof Error ? e.message : String(e);
      this.log.warn(`model-selector: get_model_hint failed: ${msg}`);
    }
  }

  private async loadEffortState(projectId: string): Promise<void> {
    try {
      const pin = await getEffortPin<string | null>(this.tauri, { projectId });
      if (this.projectId() !== projectId) return;
      this.currentEffortPin.set(pin);
    } catch (e: unknown) {
      const msg = e instanceof Error ? e.message : String(e);
      this.log.warn(`model-selector: effort pin load failed: ${msg}`);
    }
  }

  protected toggleEffortPopover(): void {
    this.open.set(false);
    this.effortOpen.update((v) => !v);
  }

  protected onEffortSliderSelect(level: string): void {
    this.currentEffortPin.set(level);
    this.effortOpen.set(false);
    this.effortSelected.emit(level);
  }
}

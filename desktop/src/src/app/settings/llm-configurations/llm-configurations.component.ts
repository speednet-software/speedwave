import {
  ChangeDetectionStrategy,
  Component,
  computed,
  effect,
  inject,
  input,
  output,
  signal,
} from '@angular/core';
import { TauriService } from '../../services/tauri.service';
import {
  addLlmConfiguration,
  getDefaultLlmPair,
  listLlmConfigurations,
  listLlmKinds,
  listLlmPairs,
  removeLlmConfiguration,
  setDefaultLlmPair,
  signOutOfLlmConfiguration,
  testLlmConfiguration,
} from '../../services/tauri-commands.generated';
import { ProjectStateService } from '../../services/project-state.service';
import { PendingChangesService } from '../../services/pending-changes.service';
import { ChatStateService } from '../../services/chat-state.service';
import { LoggerService } from '../../services/logger.service';
import { eventValue } from '../../shared/dom-event';
import { AuthTerminalComponent } from '../auth-terminal.component';
import { LlmConfigurationFormComponent, type FormMode } from './llm-configuration-form.component';
import { connectionOkText, type DiscoverResult } from '../../models/llm';
import {
  KIND_GROUP_HEADINGS,
  modelLabel,
  type ConfigurationKind,
  type ConfigurationList,
  type ConfigurationStatus,
  type ConfigurationView,
  type DefaultPair,
  type HarnessChoice,
  type KindGroup,
  type KindOption,
  type LlmConfigurationChange,
  type ModelChoice,
} from '../../models/llm-configuration';

interface OpenForm {
  mode: FormMode;
  kind: ConfigurationKind;
  group: KindGroup;
  defaultName: string;
  configuration: ConfigurationView | null;
}

const KIND_DETAIL: Record<ConfigurationKind, string> = {
  anthropic_oauth: 'claude.ai · subscription',
  anthropic_api_key: 'Anthropic · API key',
  local: 'own server',
  open_router: 'openrouter.ai · API key',
  chatgpt_oauth: 'chatgpt.com · subscription',
  openai_api_key: 'OpenAI · API key',
};

const STATUS_TEXT: Record<ConfigurationStatus, { text: string; good: boolean }> = {
  signed_in: { text: 'signed in', good: true },
  not_signed_in: { text: 'not signed in', good: false },
  key_ok: { text: 'key ok', good: true },
  key_missing: { text: 'key missing', good: false },
  server_configured: { text: 'server ok', good: true },
  server_missing: { text: 'no address', good: false },
};

/** LLM configurations and the default pair of a project. */
@Component({
  selector: 'app-llm-configurations',
  imports: [AuthTerminalComponent, LlmConfigurationFormComponent],
  changeDetection: ChangeDetectionStrategy.OnPush,
  host: { class: 'block' },
  template: `
    <section id="section-llm-configurations">
      <h2 class="view-title view-title-section text-[var(--ink)]">LLM configurations</h2>
      <p class="mt-1 text-[12.5px] text-[var(--ink-dim)]">
        Ways to reach models. Add as many as you need; each chat picks a harness and a model from
        them.
      </p>

      @if (managedByPolicy()) {
        <div
          class="mono mt-3 rounded border border-[var(--accent-dim)] bg-[var(--accent-soft)] px-3 py-2 text-[11px] text-[var(--accent)]"
          data-testid="settings-llm-managed-notice"
        >
          Managed by your organization. Model traffic goes through your organization's gateway.
        </div>
      }

      @if (loadError()) {
        <p class="mono mt-3 text-[11px] text-red-300" role="alert" data-testid="llm-load-error">
          {{ loadError() }}
        </p>
      }

      <div class="mt-4 space-y-2.5">
        @for (config of configurations(); track config.id) {
          <div
            class="rounded border border-[var(--line)] bg-[var(--bg-1)] px-3.5 py-3"
            [attr.data-testid]="'llm-config-' + config.id"
            [attr.data-kind]="config.kind"
          >
            <div class="flex flex-wrap items-center gap-2.5">
              <span
                class="mono text-[12.5px] font-medium text-[var(--ink)]"
                data-testid="llm-config-title"
                >{{ config.name }}</span
              >
              <span class="mono text-[11px] text-[var(--ink-mute)]" data-testid="llm-config-kind">{{
                detail(config)
              }}</span>
              <span
                class="pill"
                [class.green]="statusOf(config).good"
                [class.amber]="!statusOf(config).good"
                data-testid="llm-config-status"
                >{{ statusOf(config).text }}</span
              >
              <div class="ml-auto flex flex-wrap gap-1.5">
                @if (config.can_sign_in && config.status === 'not_signed_in') {
                  <button
                    type="button"
                    [class]="primary"
                    data-testid="llm-action-sign-in"
                    (click)="startSignIn(config)"
                  >
                    sign in
                  </button>
                }
                @if (config.status === 'signed_in') {
                  <button
                    type="button"
                    [class]="secondary"
                    data-testid="llm-action-log-out"
                    (click)="logOut(config)"
                  >
                    log out
                  </button>
                }
                @if (config.group === 'api_key') {
                  <button
                    type="button"
                    [class]="secondary"
                    data-testid="llm-action-replace-key"
                    (click)="openForm('key', config)"
                  >
                    replace key
                  </button>
                }
                @if (config.kind === 'local' || config.kind === 'open_router') {
                  <button
                    type="button"
                    [class]="secondary"
                    data-testid="llm-action-edit"
                    (click)="openForm('edit', config)"
                  >
                    edit
                  </button>
                }
                @if (
                  config.kind === 'local' ||
                  config.kind === 'open_router' ||
                  config.kind === 'openai_api_key'
                ) {
                  <button
                    type="button"
                    [class]="secondary"
                    data-testid="llm-action-test"
                    [disabled]="testing() === config.id"
                    (click)="test(config)"
                  >
                    test
                  </button>
                }
                @if (removing() === config.id) {
                  <button
                    type="button"
                    [class]="primary"
                    data-testid="llm-action-remove-confirm"
                    (click)="remove(config)"
                  >
                    confirm remove
                  </button>
                  <button type="button" [class]="secondary" (click)="removing.set(null)">
                    keep
                  </button>
                } @else {
                  <button
                    type="button"
                    [class]="secondary"
                    data-testid="llm-action-remove"
                    (click)="removing.set(config.id)"
                  >
                    remove
                  </button>
                }
              </div>
            </div>
            <div
              class="mt-2 flex flex-wrap items-center gap-1.5 text-[11.5px] text-[var(--ink-mute)]"
              data-testid="llm-config-works-with"
            >
              @if (config.works_with.length === 0) {
                works with: none
              } @else {
                works with
                @for (harness of config.works_with; track harness.slug) {
                  <span
                    class="mono rounded-full border border-[var(--line-strong)] px-2 text-[11px] text-[var(--ink-dim)]"
                    >{{ harness.name }}</span
                  >
                }
              }
            </div>
            @if (testResults()[config.id]; as result) {
              <p class="mono mt-2 text-[11px] text-[var(--ink-mute)]" data-testid="llm-test-result">
                {{ result }}
              </p>
            }
            @if (signingIn() === config.id) {
              <app-auth-terminal
                [project]="project()"
                [configurationId]="config.id"
                (done)="onSignInDone(config.id)"
              />
            }
            @if (form(); as open) {
              @if (open.configuration?.id === config.id) {
                <app-llm-configuration-form
                  [project]="project()"
                  [mode]="open.mode"
                  [kind]="open.kind"
                  [group]="open.group"
                  [configuration]="open.configuration"
                  (saved)="onSaved($event)"
                  (cancelled)="form.set(null)"
                />
              }
            }
          </div>
        } @empty {
          <p class="text-[12px] text-[var(--ink-mute)]" data-testid="llm-no-configurations">
            No configuration yet.
          </p>
        }
      </div>

      <div class="relative mt-4">
        <button
          type="button"
          [class]="secondary"
          data-testid="llm-add-configuration"
          (click)="menuOpen.set(!menuOpen())"
        >
          + add configuration
        </button>
        @if (menuOpen()) {
          <div
            class="mt-1 w-80 rounded border border-[var(--line-strong)] bg-[var(--bg-1)] p-1.5"
            role="menu"
            data-testid="llm-add-menu"
          >
            @for (group of menuGroups(); track group.heading) {
              <div
                class="mono px-2 pb-1 pt-2 text-[10px] uppercase tracking-widest text-[var(--ink-mute)]"
              >
                {{ group.heading }}
              </div>
              @for (option of group.options; track option.kind) {
                <button
                  type="button"
                  role="menuitem"
                  class="mono hover-bg flex w-full items-center justify-between gap-2 rounded px-2 py-1.5 text-left text-[12px] text-[var(--ink)] disabled:opacity-45"
                  [attr.data-testid]="'llm-add-' + option.kind"
                  [disabled]="!option.enabled"
                  (click)="chooseKind(option)"
                >
                  <span>{{ option.name }}</span>
                  <small class="text-[10.5px] text-[var(--ink-mute)]">{{
                    option.enabled ? harnessNames(option) : option.disabled_reason
                  }}</small>
                </button>
              }
            }
          </div>
        }
        @if (form(); as open) {
          @if (open.mode === 'add') {
            <app-llm-configuration-form
              [project]="project()"
              mode="add"
              [kind]="open.kind"
              [group]="open.group"
              [defaultName]="open.defaultName"
              (saved)="onSaved($event)"
              (cancelled)="form.set(null)"
            />
          }
        }
      </div>

      <div class="mt-8 border-t border-[var(--line)] pt-5" data-testid="llm-default-pair">
        <h2 class="view-title view-title-section text-[var(--ink)]">Default for new chats</h2>
        <p class="mt-1 text-[12.5px] text-[var(--ink-dim)]">
          Used by new chat tabs and by <code>speedwave</code> in the terminal for project
          <b>{{ project() }}</b>. A tab can switch to another pair.
        </p>
        @if (harnessChoices().length > 0) {
          <div class="mt-3 grid grid-cols-[140px_1fr] items-center gap-x-3 gap-y-2.5">
            <label class="mono text-[10px] uppercase tracking-widest" for="llm-default-harness"
              >Harness</label
            >
            <select
              id="llm-default-harness"
              [class]="field"
              data-testid="llm-default-harness"
              (change)="pickHarness(value($event))"
            >
              @if (!defaultHarness()) {
                <option value="" disabled selected>choose a harness</option>
              }
              @for (harness of harnessChoices(); track harness.slug) {
                <option [value]="harness.slug" [selected]="harness.slug === defaultHarness()">
                  {{ harness.name }}{{ harness.experimental ? ' (experimental)' : '' }}
                </option>
              }
            </select>
            <label class="mono text-[10px] uppercase tracking-widest" for="llm-default-model"
              >Model</label
            >
            <select
              id="llm-default-model"
              [class]="field"
              data-testid="llm-default-model"
              aria-describedby="llm-default-blocked"
              [disabled]="!defaultHarness()"
              (change)="pickModel(value($event))"
            >
              @if (!currentDefault()) {
                <option value="" disabled selected>choose a model</option>
              }
              @for (choice of defaultModels(); track choice.value) {
                <option
                  [value]="choice.value"
                  [selected]="choice.value === currentDefault()?.value"
                  [disabled]="choice.blocked !== null"
                >
                  {{ choice.label }}
                </option>
              }
            </select>
          </div>
          <div
            id="llm-default-blocked"
            class="text-[11px] text-[var(--ink-mute)]"
            data-testid="llm-default-blocked"
          >
            @for (reason of blockedReasons(); track reason) {
              <p class="mt-2">Models that cannot be picked: {{ reason }}</p>
            }
          </div>
          @if (defaultSaved()) {
            <p class="mono mt-2 text-[11px] text-[var(--green)]" data-testid="llm-default-saved">
              saved
            </p>
          }
        } @else {
          <p class="mt-3 text-[12px] text-[var(--ink-mute)]" data-testid="llm-default-empty">
            Add a configuration to choose a default.
          </p>
        }
      </div>
    </section>
  `,
})
export class LlmConfigurationsComponent {
  private readonly tauri = inject(TauriService);
  private readonly projectState = inject(ProjectStateService);
  private readonly pendingChanges = inject(PendingChangesService);
  private readonly chatState = inject(ChatStateService);
  private readonly log = inject(LoggerService);

  readonly project = input.required<string>();
  readonly signInTo = input<string | null>(null);
  readonly errorOccurred = output<string>();

  protected readonly primary =
    'mono rounded bg-[var(--accent)] px-2.5 py-1 text-[11px] font-medium text-[var(--on-accent)] hover:opacity-90 disabled:opacity-40';
  protected readonly secondary =
    'mono rounded border border-[var(--line-strong)] bg-[var(--bg-2)] px-2.5 py-1 text-[11px] text-[var(--ink)] hover:bg-[var(--bg-3)] disabled:opacity-40';
  protected readonly field =
    'mono w-full rounded border border-[var(--line)] bg-[var(--bg-1)] px-2 py-1.5 text-[12px] text-[var(--ink)]';

  protected readonly configurations = signal<ConfigurationView[]>([]);
  protected readonly managedByPolicy = signal(false);
  protected readonly kinds = signal<KindOption[]>([]);
  protected readonly harnessChoices = signal<HarnessChoice[]>([]);
  protected readonly defaultPair = signal<DefaultPair | null>(null);
  protected readonly loadError = signal('');
  protected readonly menuOpen = signal(false);
  protected readonly form = signal<OpenForm | null>(null);
  protected readonly signingIn = signal<string | null>(null);
  protected readonly removing = signal<string | null>(null);
  protected readonly testing = signal<string | null>(null);
  protected readonly testResults = signal<Record<string, string>>({});
  protected readonly defaultSaved = signal(false);
  private readonly pickedHarness = signal<string | null>(null);

  protected readonly menuGroups = computed(() =>
    KIND_GROUP_HEADINGS.map(({ group, heading }) => ({
      heading,
      options: this.kinds().filter((k) => k.group === group),
    })).filter((g) => g.options.length > 0)
  );

  private readonly onlyHarness = computed(() => {
    const [first, ...others] = this.harnessChoices();
    return others.length === 0 ? first?.slug : undefined;
  });

  protected readonly defaultHarness = computed(
    () => this.pickedHarness() ?? this.defaultPair()?.harness ?? this.onlyHarness()
  );

  protected readonly defaultModels = computed(() => {
    const harness = this.harnessChoices().find((h) => h.slug === this.defaultHarness());
    const listed = (harness?.models ?? []).map((m) => ({
      value: pairValue(m.configuration_id, m.model),
      label: `${modelLabel(m)} · ${m.configuration_name}`,
      blocked: policyReason(m),
    }));
    const current = this.currentDefault();
    const unlisted = current && !listed.some((m) => m.value === current.value);
    return unlisted ? [current, ...listed] : listed;
  });

  protected readonly currentDefault = computed(() => {
    const pair = this.defaultPair();
    const name = this.configurations().find((c) => c.id === pair?.configuration_id)?.name;
    return pair && pair.harness === this.defaultHarness()
      ? {
          value: pairValue(pair.configuration_id, pair.model),
          label: `${modelLabel({ model: pair.model ?? null })} · ${name ?? pair.configuration_id}`,
          blocked: null,
        }
      : null;
  });

  protected readonly blockedReasons = computed(() => [
    ...new Set(this.defaultModels().flatMap((m) => m.blocked ?? [])),
  ]);

  constructor() {
    effect(() => {
      const project = this.project();
      if (project) void this.reload(project);
    });
    effect(() => this.signingIn.set(this.signInTo()));
  }

  protected value(event: Event): string {
    return eventValue(event);
  }

  protected detail(config: ConfigurationView): string {
    return config.kind === 'local' && config.base_url ? config.base_url : KIND_DETAIL[config.kind];
  }

  protected statusOf(config: ConfigurationView): { text: string; good: boolean } {
    return STATUS_TEXT[config.status];
  }

  protected harnessNames(option: KindOption): string {
    return option.works_with.map((h) => h.name).join(', ');
  }

  protected openForm(mode: FormMode, configuration: ConfigurationView): void {
    const { kind, group } = configuration;
    this.menuOpen.set(false);
    this.form.set({ mode, kind, group, defaultName: '', configuration });
  }

  protected async chooseKind(option: KindOption): Promise<void> {
    this.menuOpen.set(false);
    if (option.group === 'subscription') {
      await this.addSubscription(option);
    } else {
      this.form.set({
        mode: 'add',
        kind: option.kind,
        group: option.group,
        defaultName: option.name,
        configuration: null,
      });
    }
  }

  protected startSignIn(config: ConfigurationView): void {
    this.signingIn.set(config.id);
  }

  protected async onSignInDone(configurationId: string): Promise<void> {
    this.signingIn.set(null);
    void this.chatState.signInChanged(this.project(), configurationId);
    await this.afterChange();
  }

  protected async logOut(config: ConfigurationView): Promise<void> {
    await this.guard(async () => {
      await signOutOfLlmConfiguration(this.tauri, { project: this.project(), id: config.id });
      void this.chatState.signInChanged(this.project(), config.id);
      await this.afterChange();
    });
  }

  protected async remove(config: ConfigurationView): Promise<void> {
    this.removing.set(null);
    await this.guard(async () => {
      const change = await removeLlmConfiguration<LlmConfigurationChange>(this.tauri, {
        project: this.project(),
        id: config.id,
      });
      await this.applyChange(change);
    });
  }

  protected async test(config: ConfigurationView): Promise<void> {
    this.testing.set(config.id);
    let text: string;
    try {
      const result = await testLlmConfiguration<DiscoverResult>(this.tauri, {
        project: this.project(),
        id: config.id,
      });
      text = connectionOkText(result.models);
    } catch (e: unknown) {
      text = e instanceof Error ? e.message : String(e);
    }
    this.testResults.update((all) => ({ ...all, [config.id]: text }));
    this.testing.set(null);
  }

  protected async onSaved(change: LlmConfigurationChange): Promise<void> {
    this.form.set(null);
    await this.applyChange(change);
  }

  protected async pickHarness(slug: string): Promise<void> {
    this.pickedHarness.set(slug);
    const first = this.harnessChoices()
      .find((h) => h.slug === slug)
      ?.models.find((m) => policyReason(m) === null);
    if (first) await this.storeDefault(slug, first.configuration_id, first.model);
  }

  protected async pickModel(value: string): Promise<void> {
    const harness = this.defaultHarness();
    const choice = this.harnessChoices()
      .find((h) => h.slug === harness)
      ?.models.find((m) => pairValue(m.configuration_id, m.model) === value);
    if (harness && choice) await this.storeDefault(harness, choice.configuration_id, choice.model);
  }

  private async addSubscription(option: KindOption): Promise<void> {
    await this.guard(async () => {
      const change = await addLlmConfiguration<LlmConfigurationChange>(this.tauri, {
        project: this.project(),
        configuration: { kind: option.kind },
      });
      await this.applyChange(change);
      if (change.configuration?.can_sign_in) this.signingIn.set(change.configuration.id);
    });
  }

  private async storeDefault(
    harness: string,
    configurationId: string,
    model: string | null
  ): Promise<void> {
    await this.guard(async () => {
      const pair: DefaultPair = { harness, model, configuration_id: configurationId };
      await setDefaultLlmPair(this.tauri, { project: this.project(), pair });
      this.defaultPair.set(pair);
      this.defaultSaved.set(true);
      await this.afterChange();
    });
  }

  private async applyChange(change: LlmConfigurationChange): Promise<void> {
    if (change.restage_error) this.errorOccurred.emit(change.restage_error);
    await this.afterChange();
  }

  private async afterChange(): Promise<void> {
    const project = this.project();
    await this.reload(project);
    void this.chatState.refreshChatPairs();
    void this.pendingChanges.refresh(project);
    void this.projectState.refreshReadiness(project);
  }

  private async guard(work: () => Promise<void>): Promise<void> {
    try {
      await work();
    } catch (e: unknown) {
      this.errorOccurred.emit(e instanceof Error ? e.message : String(e));
    }
  }

  private async reload(project: string): Promise<void> {
    try {
      const [list, kinds, choices, pair] = await Promise.all([
        listLlmConfigurations<ConfigurationList>(this.tauri, { project }),
        listLlmKinds<KindOption[]>(this.tauri, { project }),
        listLlmPairs<HarnessChoice[]>(this.tauri, { project }),
        getDefaultLlmPair<DefaultPair | null>(this.tauri, { project }),
      ]);
      if (this.project() === project) {
        this.configurations.set(list.configurations);
        this.managedByPolicy.set(list.managed_by_policy);
        this.kinds.set(kinds);
        this.harnessChoices.set(choices.filter((h) => h.models.length > 0));
        this.defaultPair.set(pair);
        this.pickedHarness.set(null);
        this.loadError.set('');
      }
    } catch (e: unknown) {
      this.log.warn(`llm-configurations: load failed: ${e instanceof Error ? e.name : 'error'}`);
      this.loadError.set('Could not load the LLM configurations.');
    }
  }
}

function policyReason(choice: ModelChoice): string | null {
  return choice.unavailable?.by_policy ? choice.unavailable.reason : null;
}

function pairValue(configurationId: string, model: string | null | undefined): string {
  return `${configurationId}|${model ?? ''}`;
}

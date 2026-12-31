import {
  ChangeDetectionStrategy,
  Component,
  computed,
  inject,
  input,
  output,
  signal,
} from '@angular/core';
import { TauriService } from '../../services/tauri.service';
import {
  addLlmConfiguration,
  discoverLlmModels,
  updateLlmConfiguration,
} from '../../services/tauri-commands.generated';
import { eventValue } from '../../shared/dom-event';
import type { DiscoveredModel, DiscoverResult } from '../../models/llm';
import type {
  ConfigurationKind,
  ConfigurationView,
  LlmConfigurationChange,
  LlmConfigurationUpdate,
  NewLlmConfiguration,
} from '../../models/llm-configuration';

/** What the form does with the configuration it shows. */
export type FormMode = 'add' | 'edit' | 'key';

const HTTP_STATUS_ERR_PREFIX = 'LLM server returned HTTP ';

const INPUT_CLASS =
  'mono w-full rounded border border-[var(--line)] bg-[var(--bg-1)] px-2 py-1.5 text-[12px] text-[var(--ink)]';
const LABEL_CLASS = 'mono mb-1 block text-[10px] uppercase tracking-widest text-[var(--ink-mute)]';
const PRIMARY_CLASS =
  'mono rounded bg-[var(--accent)] px-3 py-1 text-[11px] font-medium text-[var(--on-accent)] hover:opacity-90 disabled:cursor-not-allowed disabled:opacity-40';
const SECONDARY_CLASS =
  'mono rounded border border-[var(--line-strong)] bg-[var(--bg-2)] px-3 py-1 text-[11px] text-[var(--ink)] hover:bg-[var(--bg-3)] disabled:cursor-not-allowed disabled:opacity-40';

function blankToNull(value: string): string | null {
  return value.trim() === '' ? null : value;
}

function classifyDiscoveryFailure(msg: string): string {
  let text = 'Connection failed. Check the network and the address, then test again.';
  if (msg === 'auth') text = 'Authentication failed. Check the API key.';
  else if (msg === 'unsupported') text = 'The server does not list its models.';
  else if (msg === 'empty') text = 'The server lists no models.';
  else if (msg === 'LLM server returned an HTML response')
    text = 'The address answered with a web page, not an LLM server.';
  else if (msg.startsWith(HTTP_STATUS_ERR_PREFIX))
    text = `The server answered with an error (${msg.slice(HTTP_STATUS_ERR_PREFIX.length)}).`;
  return text;
}

/** Form to add a configuration, edit one, or replace its key. */
@Component({
  selector: 'app-llm-configuration-form',
  changeDetection: ChangeDetectionStrategy.OnPush,
  template: `
    <form
      class="mt-3 rounded border border-[var(--line)] bg-[var(--bg-1)] px-3 py-3"
      data-testid="llm-configuration-form"
      (submit)="$event.preventDefault(); save()"
    >
      @if (mode() !== 'key') {
        <label [class]="labelClass" for="llm-config-name">name</label>
        <input
          id="llm-config-name"
          type="text"
          [class]="inputClass"
          [value]="name()"
          [placeholder]="defaultName()"
          data-testid="llm-config-name"
          (input)="name.set(value($event))"
        />
      }

      @if (kind() === 'local') {
        <label [class]="labelClass + ' mt-3'" for="llm-config-url">base_url</label>
        <input
          id="llm-config-url"
          type="text"
          [class]="inputClass"
          [value]="baseUrl()"
          placeholder="http://host.docker.internal:4000"
          data-testid="llm-config-base-url"
          (input)="onBaseUrl(value($event))"
        />
      }

      <label [class]="labelClass + ' mt-3'" for="llm-config-key">{{ keyLabel() }}</label>
      <input
        id="llm-config-key"
        type="password"
        autocomplete="off"
        spellcheck="false"
        [class]="inputClass"
        [value]="apiKey()"
        [placeholder]="keyPlaceholder()"
        data-testid="llm-config-api-key"
        (input)="onApiKey(value($event))"
      />

      @if (testable()) {
        <button
          type="button"
          [class]="primaryClass + ' mt-3'"
          data-testid="llm-config-test"
          [disabled]="testing() || !canTest()"
          (click)="runTest()"
        >
          {{ testing() ? 'testing connection...' : 'test connection' }}
        </button>
        @if (testError()) {
          <p class="mono mt-1 text-[11px] text-[var(--amber)]" data-testid="llm-config-test-error">
            {{ testError() }}
          </p>
        }
        @if (models(); as found) {
          <p class="mono mt-2 text-[11px] text-[var(--ink-mute)]" data-testid="llm-config-test-ok">
            Connection OK, {{ found.length }} models.
          </p>
          @if (kind() === 'local') {
            <label [class]="labelClass + ' mt-3'" for="llm-config-model">model</label>
            <select
              id="llm-config-model"
              [class]="inputClass"
              data-testid="llm-config-model"
              (change)="model.set(value($event))"
            >
              @for (m of found; track m.id) {
                <option [value]="m.id" [selected]="m.id === chosenModel()">{{ m.id }}</option>
              }
            </select>
          }
        }
      }

      @if (kind() === 'local' && mode() !== 'key') {
        <details class="mt-3">
          <summary
            class="mono cursor-pointer text-[10px] uppercase tracking-widest text-[var(--ink-mute)]"
          >
            advanced
          </summary>
          <label [class]="labelClass + ' mt-2'" for="llm-config-headers">custom_headers</label>
          <textarea
            id="llm-config-headers"
            rows="3"
            spellcheck="false"
            [class]="inputClass"
            [value]="customHeaders()"
            [placeholder]="
              configuration()?.has_custom_headers ? 'saved, type to replace' : 'X-Tenant-ID: foo'
            "
            data-testid="llm-config-headers"
            (input)="customHeaders.set(value($event))"
          ></textarea>
          <p class="mono mt-1 text-[10px] text-[var(--ink-mute)]">
            One header per line, <code>Name: Value</code>. Cannot set Authorization. Sessions with
            custom headers bypass the proxy (no usage tracking).
          </p>
        </details>
      }

      @if (saveError()) {
        <p class="mono mt-3 text-[11px] text-red-300" role="alert" data-testid="llm-config-error">
          {{ saveError() }}
        </p>
      }

      <div class="mt-4 flex items-center gap-2">
        <button
          type="submit"
          [class]="primaryClass"
          data-testid="llm-config-save"
          [disabled]="saving() || !canSave()"
        >
          {{ saving() ? 'saving...' : 'save' }}
        </button>
        <button
          type="button"
          [class]="secondaryClass"
          data-testid="llm-config-cancel"
          (click)="cancelled.emit()"
        >
          cancel
        </button>
      </div>
    </form>
  `,
})
export class LlmConfigurationFormComponent {
  private readonly tauri = inject(TauriService);

  readonly project = input.required<string>();
  readonly mode = input.required<FormMode>();
  readonly kind = input.required<ConfigurationKind>();
  readonly defaultName = input('');
  readonly configuration = input<ConfigurationView | null>(null);

  readonly saved = output<LlmConfigurationChange>();
  readonly cancelled = output<void>();

  protected readonly inputClass = INPUT_CLASS;
  protected readonly labelClass = LABEL_CLASS;
  protected readonly primaryClass = PRIMARY_CLASS;
  protected readonly secondaryClass = SECONDARY_CLASS;

  protected readonly name = signal('');
  protected readonly baseUrl = signal('');
  protected readonly apiKey = signal('');
  protected readonly customHeaders = signal('');
  protected readonly model = signal('');
  protected readonly models = signal<DiscoveredModel[] | null>(null);
  protected readonly testing = signal(false);
  protected readonly testError = signal('');
  protected readonly saving = signal(false);
  protected readonly saveError = signal('');
  private touched = false;

  protected readonly testable = computed(
    () => this.kind() === 'local' || this.kind() === 'open_router'
  );
  protected readonly keyLabel = computed(() =>
    this.kind() === 'local' ? 'api_key (optional)' : 'api_key'
  );
  protected readonly keyPlaceholder = computed(() =>
    this.configuration()?.has_api_key ? 'saved, type to replace' : 'api key'
  );
  protected readonly chosenModel = computed(
    () => this.model() || this.configuration()?.model || this.models()?.[0]?.id || ''
  );
  protected readonly canTest = computed(
    () => this.kind() !== 'local' || this.effectiveUrl() !== ''
  );
  protected readonly canSave = computed(() => {
    const key = this.apiKey().trim() !== '';
    const hasKey = this.configuration()?.has_api_key ?? false;
    let ok = true;
    if (this.kind() === 'local') ok = this.effectiveUrl() !== '';
    else if (this.isKeyKind()) ok = key || hasKey;
    return ok;
  });

  protected value(event: Event): string {
    return eventValue(event);
  }

  protected onBaseUrl(value: string): void {
    this.baseUrl.set(value);
    this.invalidateTest();
  }

  protected onApiKey(value: string): void {
    this.apiKey.set(value);
    this.invalidateTest();
  }

  protected async runTest(): Promise<void> {
    this.testing.set(true);
    this.testError.set('');
    try {
      const provider = this.kind() === 'local' ? 'local' : 'openrouter';
      const args: Record<string, unknown> = {
        provider,
        baseUrl: provider === 'local' ? this.effectiveUrl() : '',
        project: this.project(),
      };
      if (this.apiKey().trim() !== '') args['apiKey'] = this.apiKey();
      if (this.customHeaders().trim() !== '') args['customHeaders'] = this.customHeaders();
      const result = await discoverLlmModels<DiscoverResult>(this.tauri, { args });
      if (result.messages_endpoint_ok === false) {
        this.testError.set('The server does not answer the Messages API.');
        this.models.set(null);
      } else {
        this.models.set(result.models);
      }
    } catch (e: unknown) {
      this.models.set(null);
      this.testError.set(classifyDiscoveryFailure(e instanceof Error ? e.message : String(e)));
    } finally {
      this.testing.set(false);
    }
  }

  protected async save(): Promise<void> {
    this.saving.set(true);
    this.saveError.set('');
    try {
      if (this.testable() && this.mustTestBeforeSaving() && this.models() === null) {
        await this.runTest();
      }
      if (this.testable() && this.mustTestBeforeSaving() && this.models() === null) {
        this.saveError.set('Fix the connection to save.');
      } else {
        this.saved.emit(await this.persist());
      }
    } catch (e: unknown) {
      this.saveError.set(e instanceof Error ? e.message : String(e));
    } finally {
      this.saving.set(false);
    }
  }

  private persist(): Promise<LlmConfigurationChange> {
    const project = this.project();
    const existing = this.configuration();
    let result: Promise<LlmConfigurationChange>;
    if (existing) {
      result = updateLlmConfiguration<LlmConfigurationChange>(this.tauri, {
        project,
        id: existing.id,
        update: this.buildUpdate(),
      });
    } else {
      result = addLlmConfiguration<LlmConfigurationChange>(this.tauri, {
        project,
        configuration: this.buildNew(),
      });
    }
    return result;
  }

  private buildNew(): NewLlmConfiguration {
    const configuration: NewLlmConfiguration = { kind: this.kind() };
    if (this.name().trim() !== '') configuration.name = this.name().trim();
    if (this.kind() === 'local') {
      configuration.base_url = this.effectiveUrl();
      configuration.model = this.chosenModel() || null;
      configuration.context_tokens = this.contextTokensOf(this.chosenModel());
      configuration.custom_headers = blankToNull(this.customHeaders());
    }
    configuration.api_key = blankToNull(this.apiKey());
    return configuration;
  }

  private buildUpdate(): LlmConfigurationUpdate {
    const update: LlmConfigurationUpdate = {
      clear_api_key: false,
      clear_custom_headers: false,
      api_key: blankToNull(this.apiKey()),
    };
    if (this.mode() === 'edit') {
      if (this.name().trim() !== '') update.name = this.name().trim();
      if (this.kind() === 'local') {
        update.base_url = this.effectiveUrl();
        update.model = this.chosenModel() || null;
        update.context_tokens = this.contextTokensOf(this.chosenModel());
        update.custom_headers = blankToNull(this.customHeaders());
      }
    }
    return update;
  }

  private contextTokensOf(model: string): number | null {
    return this.models()?.find((m) => m.id === model)?.context_tokens ?? null;
  }

  private effectiveUrl(): string {
    return (this.baseUrl() || this.configuration()?.base_url || '').trim();
  }

  private isKeyKind(): boolean {
    const kind = this.kind();
    return kind === 'anthropic_api_key' || kind === 'openai_api_key' || kind === 'open_router';
  }

  private mustTestBeforeSaving(): boolean {
    const existing = this.configuration();
    const changed =
      this.touched ||
      !existing ||
      (this.kind() === 'local' && this.effectiveUrl() !== (existing.base_url ?? ''));
    return changed;
  }

  private invalidateTest(): void {
    this.touched = true;
    this.models.set(null);
    this.testError.set('');
  }
}

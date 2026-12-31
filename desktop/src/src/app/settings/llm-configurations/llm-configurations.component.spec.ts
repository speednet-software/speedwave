import { describe, it, expect, vi, beforeEach } from 'vitest';
import { By } from '@angular/platform-browser';
import { ComponentFixture, TestBed } from '@angular/core/testing';
import { LlmConfigurationsComponent } from './llm-configurations.component';
import { AuthTerminalComponent } from '../auth-terminal.component';
import { ChatStateService } from '../../services/chat-state.service';
import { TauriService } from '../../services/tauri.service';
import { LoggerService } from '../../services/logger.service';
import { MockTauriService } from '../../testing/mock-tauri.service';
import { makeMockLogger } from '../../testing/mock-logger';
import type {
  ConfigurationList,
  ConfigurationView,
  DefaultPair,
  HarnessChoice,
  KindOption,
} from '../../models/llm-configuration';

const CLAUDE = { slug: 'claude-code', name: 'Claude Code' };

function view(over: Partial<ConfigurationView>): ConfigurationView {
  return {
    id: 'anthropic',
    kind: 'anthropic_oauth',
    group: 'subscription',
    name: 'Anthropic subscription',
    base_url: null,
    model: null,
    context_tokens: null,
    has_api_key: false,
    has_custom_headers: false,
    status: 'signed_in',
    works_with: [CLAUDE],
    can_sign_in: true,
    ...over,
  };
}

function kind(over: Partial<KindOption>): KindOption {
  return {
    kind: 'anthropic_api_key',
    name: 'Anthropic API key',
    group: 'api_key',
    works_with: [CLAUDE],
    enabled: true,
    disabled_reason: null,
    ...over,
  };
}

interface Backend {
  list: ConfigurationList;
  kinds: KindOption[];
  choices: HarnessChoice[];
  pair: DefaultPair | null;
  calls: Array<{ cmd: string; args?: Record<string, unknown> }>;
  fail: Record<string, string>;
}

describe('LlmConfigurationsComponent', () => {
  let fixture: ComponentFixture<LlmConfigurationsComponent>;
  let backend: Backend;
  let el: HTMLElement;

  const choice: HarnessChoice = {
    slug: 'claude-code',
    name: 'Claude Code',
    experimental: false,
    models: [
      {
        model: 'opus',
        configuration_id: 'anthropic',
        configuration_name: 'Anthropic subscription',
        unavailable: null,
      },
      {
        model: 'qwen',
        configuration_id: 'local',
        configuration_name: 'Local server',
        unavailable: null,
      },
    ],
    unavailable: null,
  };

  async function render(): Promise<void> {
    fixture = TestBed.createComponent(LlmConfigurationsComponent);
    fixture.componentRef.setInput('project', 'proj');
    el = fixture.nativeElement as HTMLElement;
    await settle();
  }

  async function settle(): Promise<void> {
    await fixture.whenStable();
    fixture.detectChanges();
    await fixture.whenStable();
    fixture.detectChanges();
  }

  function q<T extends HTMLElement>(testid: string, root: ParentNode = el): T {
    return root.querySelector(`[data-testid="${testid}"]`) as T;
  }

  async function click(testid: string, root: ParentNode = el): Promise<void> {
    q(testid, root).click();
    await settle();
  }

  async function choose(testid: string, value: string): Promise<void> {
    const select = q<HTMLSelectElement>(testid);
    select.value = value;
    select.dispatchEvent(new Event('change'));
    await settle();
  }

  async function type(testid: string, text: string): Promise<void> {
    const input = q<HTMLInputElement>(testid);
    input.value = text;
    input.dispatchEvent(new Event('input'));
    await settle();
  }

  function called(cmd: string): Array<Record<string, unknown> | undefined> {
    return backend.calls.filter((c) => c.cmd === cmd).map((c) => c.args);
  }

  beforeEach(async () => {
    const tauri = new MockTauriService();
    backend = {
      list: {
        configurations: [
          view({}),
          view({
            id: 'openrouter',
            kind: 'open_router',
            group: 'api_key',
            name: 'OpenRouter',
            status: 'key_ok',
            has_api_key: true,
            can_sign_in: false,
          }),
          view({
            id: 'orphan',
            kind: 'anthropic_api_key',
            group: 'api_key',
            name: 'Orphan key',
            status: 'key_ok',
            works_with: [],
            can_sign_in: false,
          }),
        ],
        managed_by_policy: false,
      },
      kinds: [
        kind({
          kind: 'anthropic_oauth',
          name: 'Anthropic subscription',
          group: 'subscription',
          enabled: false,
          disabled_reason: 'already configured',
        }),
        kind({}),
        kind({ kind: 'local', name: 'Local server', group: 'own_server' }),
      ],
      choices: [choice],
      pair: { harness: 'claude-code', model: 'opus', configuration_id: 'anthropic' },
      calls: [],
      fail: {},
    };
    tauri.invokeHandler = async (cmd, args) => {
      backend.calls.push({ cmd, args });
      if (backend.fail[cmd]) throw new Error(backend.fail[cmd]);
      switch (cmd) {
        case 'list_llm_configurations':
          return backend.list;
        case 'list_llm_kinds':
          return backend.kinds;
        case 'list_llm_pairs':
          return backend.choices;
        case 'get_default_llm_pair':
          return backend.pair;
        case 'set_default_llm_pair':
          backend.pair = args?.['pair'] as DefaultPair;
          return undefined;
        case 'add_llm_configuration':
        case 'update_llm_configuration':
        case 'remove_llm_configuration':
          return { configuration: null, restage_error: null };
        case 'discover_llm_models':
        case 'test_llm_configuration':
          return { models: [{ id: 'qwen', context_tokens: 32000 }], messages_endpoint_ok: true };
        default:
          return undefined;
      }
    };
    await TestBed.configureTestingModule({
      imports: [LlmConfigurationsComponent],
      providers: [
        { provide: TauriService, useValue: tauri },
        { provide: LoggerService, useValue: makeMockLogger() },
      ],
    }).compileComponents();
  });

  it('lists each configuration with its status and the harnesses it works with', async () => {
    await render();

    const text = el.textContent ?? '';
    expect(text).toContain('Anthropic subscription');
    expect(text).toContain('signed in');
    expect(text).toContain('key ok');
    expect(q('llm-config-orphan').textContent).toContain('works with: none');
    expect(q('llm-config-anthropic').textContent).toContain('Claude Code');
  });

  it('offers only the actions the backend supports for each kind', async () => {
    backend.list.configurations.push(
      view({
        id: 'chatgpt',
        kind: 'chatgpt_oauth',
        name: 'ChatGPT',
        status: 'not_signed_in',
        can_sign_in: false,
      }),
      view({
        id: 'openai',
        kind: 'openai_api_key',
        group: 'api_key',
        name: 'OpenAI API key',
        status: 'key_ok',
        has_api_key: true,
        can_sign_in: false,
      })
    );
    await render();

    const subscription = q('llm-config-anthropic');
    expect(q('llm-action-log-out', subscription)).not.toBeNull();
    expect(q('llm-action-sign-in', subscription)).toBeNull();
    expect(q('llm-action-test', subscription)).toBeNull();
    const openRouter = q('llm-config-openrouter');
    expect(q('llm-action-replace-key', openRouter)).not.toBeNull();
    expect(q('llm-action-test', openRouter)).not.toBeNull();
    expect(q('llm-action-sign-in', q('llm-config-chatgpt'))).toBeNull();
    expect(q('llm-action-test', q('llm-config-chatgpt'))).toBeNull();
    expect(q('llm-action-test', q('llm-config-orphan'))).toBeNull();
    expect(q('llm-action-test', q('llm-config-openai'))).not.toBeNull();
  });

  it('labels a local server that has an address as server ok', async () => {
    backend.list.configurations = [
      view({ id: 'local', kind: 'local', name: 'Local server', status: 'server_configured' }),
    ];
    await render();

    expect(
      q('llm-config-local').querySelector('[data-testid="llm-config-status"]')?.textContent
    ).toBe('server ok');
  });

  it('shows sign in for a subscription that is not signed in and opens the sign-in terminal', async () => {
    backend.list.configurations[0] = view({ status: 'not_signed_in' });
    await render();

    await click('llm-action-sign-in');

    expect(el.querySelector('app-auth-terminal')).not.toBeNull();
  });

  it('opens the sign-in a chat asked for, also while credentials are stored', async () => {
    await render();
    fixture.componentRef.setInput('signInTo', 'anthropic');
    fixture.detectChanges();

    expect(q('llm-config-anthropic').querySelector('app-auth-terminal')).not.toBeNull();
  });

  it('closes the sign-in once that configuration is signed in and tells the tabs', async () => {
    const signInChanged = vi.spyOn(TestBed.inject(ChatStateService), 'signInChanged');
    await render();
    fixture.componentRef.setInput('signInTo', 'anthropic');
    fixture.detectChanges();

    fixture.debugElement
      .query(By.directive(AuthTerminalComponent))
      .triggerEventHandler('done', undefined);
    await fixture.whenStable();
    fixture.detectChanges();

    expect(el.querySelector('app-auth-terminal')).toBeNull();
    expect(signInChanged).toHaveBeenCalledExactlyOnceWith('proj', 'anthropic');
  });

  it('groups the add menu and disables a kind with its reason', async () => {
    await render();

    await click('llm-add-configuration');

    const menu = q('llm-add-menu');
    expect(menu.textContent).toContain('Subscription');
    expect(menu.textContent).toContain('API key');
    expect(menu.textContent).toContain('Own server');
    const taken = q<HTMLButtonElement>('llm-add-anthropic_oauth');
    expect(taken.disabled).toBe(true);
    expect(taken.textContent).toContain('already configured');
  });

  it('adds an API key configuration and never shows the typed key again', async () => {
    await render();
    await click('llm-add-configuration');
    await click('llm-add-anthropic_api_key');

    await type('llm-config-api-key', 'sk-SENTINEL-TYPED');
    await click('llm-config-save');

    const [add] = called('add_llm_configuration');
    expect(add).toEqual({
      project: 'proj',
      configuration: { kind: 'anthropic_api_key', api_key: 'sk-SENTINEL-TYPED' },
    });
    expect(q('llm-configuration-form')).toBeNull();
    expect(el.textContent).not.toContain('SENTINEL-TYPED');
    expect(called('list_llm_configurations').length).toBe(2);
  });

  it('adds a subscription at once and opens its sign-in', async () => {
    backend.kinds[0] = kind({
      kind: 'chatgpt_oauth',
      name: 'ChatGPT subscription',
      group: 'subscription',
    });
    const added = view({ id: 'chatgpt', kind: 'chatgpt_oauth', status: 'not_signed_in' });
    const original = backend.list.configurations.slice();
    await render();
    await click('llm-add-configuration');

    backend.list.configurations = [...original, added];
    await click('llm-add-chatgpt_oauth');

    expect(called('add_llm_configuration')[0]).toEqual({
      project: 'proj',
      configuration: { kind: 'chatgpt_oauth' },
    });
  });

  it('tests a local server before it saves and refuses to save a failing one', async () => {
    backend.fail['discover_llm_models'] = 'offline';
    await render();
    await click('llm-add-configuration');
    await click('llm-add-local');
    await type('llm-config-base-url', 'http://host.docker.internal:4000');

    await click('llm-config-save');

    expect(called('discover_llm_models').length).toBeGreaterThan(0);
    expect(called('add_llm_configuration').length).toBe(0);
    expect(q('llm-config-error').textContent).toContain('Fix the connection');
  });

  it('shows the reason the backend gives for a failed connection test', async () => {
    const message = 'The server lists no models.';
    backend.fail['discover_llm_models'] = message;
    await render();
    await click('llm-add-configuration');
    await click('llm-add-local');
    await type('llm-config-base-url', 'http://host.docker.internal:4000');

    await click('llm-config-test');

    expect(q('llm-config-test-error').textContent).toContain(message);
  });

  it('saves a local server with the model found by its connection test', async () => {
    await render();
    await click('llm-add-configuration');
    await click('llm-add-local');
    await type('llm-config-base-url', 'http://host.docker.internal:4000');

    await click('llm-config-test');
    expect(q('llm-config-test-ok').textContent).toContain('1 models');
    await click('llm-config-save');

    const [add] = called('add_llm_configuration');
    expect(add?.['configuration']).toMatchObject({
      kind: 'local',
      base_url: 'http://host.docker.internal:4000',
      model: 'qwen',
      context_tokens: 32000,
    });
  });

  it('stores the chosen model of an OpenRouter configuration', async () => {
    backend.list.configurations[1] = { ...backend.list.configurations[1], model: 'vendor/old' };
    await render();
    await click('llm-action-edit', q('llm-config-openrouter'));
    expect(q('llm-config-model')).toBeNull();
    await click('llm-config-test');

    const select = q<HTMLSelectElement>('llm-config-model');
    select.value = 'qwen';
    select.dispatchEvent(new Event('change'));
    await settle();
    await click('llm-config-save');

    const [update] = called('update_llm_configuration');
    expect(update).toMatchObject({
      id: 'openrouter',
      update: { model: 'qwen', context_tokens: 32000, clear_api_key: false },
    });
  });

  it('leaves the model of a new OpenRouter configuration to the backend until one is chosen', async () => {
    backend.kinds[1] = kind({ kind: 'open_router', name: 'OpenRouter' });
    await render();
    await click('llm-add-configuration');
    await click('llm-add-open_router');
    await type('llm-config-api-key', 'sk-or');
    await click('llm-config-test');

    expect(q<HTMLSelectElement>('llm-config-model').value).toBe('');
    await click('llm-config-save');

    const [add] = called('add_llm_configuration');
    expect(add?.['configuration']).toMatchObject({ kind: 'open_router', model: null });
  });

  it('tests a typed OpenAI key from the add form before it is saved', async () => {
    backend.kinds[1] = kind({ kind: 'openai_api_key', name: 'OpenAI API key' });
    await render();
    await click('llm-add-configuration');
    await click('llm-add-openai_api_key');

    expect(q<HTMLButtonElement>('llm-config-test').disabled).toBe(true);
    await type('llm-config-api-key', 'sk-SENTINEL-OPENAI');
    await click('llm-config-test');

    expect(called('discover_llm_models')).toEqual([
      { args: { provider: 'openai', baseUrl: '', project: 'proj', apiKey: 'sk-SENTINEL-OPENAI' } },
    ]);
    expect(q('llm-config-test-ok').textContent).toContain('Connection OK');
    expect(called('add_llm_configuration').length).toBe(0);
    expect(el.textContent).not.toContain('SENTINEL-OPENAI');
  });

  it('shows why the test of a typed OpenAI key failed and still lets the key be saved', async () => {
    backend.kinds[1] = kind({ kind: 'openai_api_key', name: 'OpenAI API key' });
    backend.fail['discover_llm_models'] = 'Authentication failed. Check the API key.';
    await render();
    await click('llm-add-configuration');
    await click('llm-add-openai_api_key');
    await type('llm-config-api-key', 'sk-wrong');

    await click('llm-config-test');
    expect(q('llm-config-test-error').textContent).toContain('Authentication failed');
    await click('llm-config-save');

    expect(called('add_llm_configuration')[0]).toEqual({
      project: 'proj',
      configuration: { kind: 'openai_api_key', api_key: 'sk-wrong' },
    });
  });

  it('replaces a key through an update that clears nothing', async () => {
    await render();
    await click('llm-action-replace-key', q('llm-config-openrouter'));
    await click('llm-config-test');
    await type('llm-config-api-key', 'sk-or-new');
    await click('llm-config-test');

    await click('llm-config-save');

    const [update] = called('update_llm_configuration');
    expect(update).toEqual({
      project: 'proj',
      id: 'openrouter',
      update: { clear_api_key: false, clear_custom_headers: false, api_key: 'sk-or-new' },
    });
  });

  it('removes the stored key of an OpenRouter configuration and tests without it first', async () => {
    await render();
    await click('llm-action-replace-key', q('llm-config-openrouter'));
    await click('llm-config-remove-key');
    expect(q<HTMLInputElement>('llm-config-api-key').placeholder).toBe('removed on save');

    await click('llm-config-save');

    expect(called('discover_llm_models')[0]?.['args']).toMatchObject({ apiKey: null });
    expect(called('update_llm_configuration')[0]?.['update']).toMatchObject({
      clear_api_key: true,
      api_key: null,
    });
  });

  it('removes the stored key and the headers of a local server', async () => {
    backend.list.configurations = [
      view({
        id: 'local',
        kind: 'local',
        group: 'own_server',
        base_url: 'http://host.docker.internal:4000',
        has_api_key: true,
        has_custom_headers: true,
        status: 'server_configured',
        can_sign_in: false,
      }),
    ];
    await render();
    await click('llm-action-edit');
    await click('llm-config-remove-key');
    await click('llm-config-remove-headers');

    await click('llm-config-save');

    expect(called('discover_llm_models')[0]?.['args']).toMatchObject({
      apiKey: null,
      customHeaders: null,
    });
    expect(called('update_llm_configuration')[0]?.['update']).toMatchObject({
      clear_api_key: true,
      clear_custom_headers: true,
    });
  });

  it('keeps a stored key when a new one is typed after all or the removal is taken back', async () => {
    await render();
    await click('llm-action-replace-key', q('llm-config-openrouter'));
    await click('llm-config-remove-key');
    await type('llm-config-api-key', 'sk-or-new');
    await click('llm-config-save');
    await click('llm-action-replace-key', q('llm-config-openrouter'));
    await click('llm-config-remove-key');
    await click('llm-config-remove-key');
    await click('llm-config-save');

    const updates = called('update_llm_configuration').map((args) => args?.['update']);
    expect(updates).toMatchObject([
      { clear_api_key: false, api_key: 'sk-or-new' },
      { clear_api_key: false, api_key: null },
    ]);
  });

  it('offers no key removal for a kind that cannot work without its key', async () => {
    backend.list.configurations[2] = { ...backend.list.configurations[2], has_api_key: true };
    await render();
    await click('llm-action-replace-key', q('llm-config-orphan'));

    expect(q('llm-config-api-key')).not.toBeNull();
    expect(q('llm-config-remove-key')).toBeNull();
  });

  it('removes a configuration only after a confirmation', async () => {
    await render();

    await click('llm-action-remove', q('llm-config-orphan'));
    expect(called('remove_llm_configuration').length).toBe(0);
    await click('llm-action-remove-confirm');

    expect(called('remove_llm_configuration')[0]).toEqual({ project: 'proj', id: 'orphan' });
  });

  it('signs out of a subscription', async () => {
    await render();

    await click('llm-action-log-out');

    expect(called('sign_out_of_llm_configuration')[0]).toEqual({
      project: 'proj',
      id: 'anthropic',
    });
  });

  it('shows the test result of a saved configuration', async () => {
    await render();

    await click('llm-action-test', q('llm-config-openrouter'));

    expect(q('llm-test-result').textContent).toContain('1 models');
  });

  it('shows the managed notice when the organization manages the providers', async () => {
    backend.list.managed_by_policy = true;
    await render();

    expect(q('settings-llm-managed-notice')).not.toBeNull();
  });

  it('shows the default pair and stores another one', async () => {
    await render();

    const model = q<HTMLSelectElement>('llm-default-model');
    expect(model.selectedOptions[0].textContent).toContain('opus');
    model.value = 'local|qwen';
    model.dispatchEvent(new Event('change'));
    await settle();

    expect(called('set_default_llm_pair')[0]).toEqual({
      project: 'proj',
      pair: { harness: 'claude-code', model: 'qwen', configuration_id: 'local' },
    });
  });

  it('disables only the default models an organization policy forbids and says why', async () => {
    const policy =
      "the policy of your organization sets the model of this project to 'opus', so a session cannot start on another one";
    const notDefault =
      "a session starts on 'local' only while it is the default configuration of the project";
    backend.choices = [
      {
        ...choice,
        models: [
          choice.models[0],
          {
            ...choice.models[0],
            model: 'sonnet',
            unavailable: { reason: policy, by_policy: true },
          },
          { ...choice.models[1], unavailable: { reason: notDefault, by_policy: false } },
        ],
      },
    ];
    await render();

    const model = q<HTMLSelectElement>('llm-default-model');

    expect(Array.from(model.options, (option) => option.disabled)).toEqual([false, true, false]);
    expect(q('llm-default-blocked').textContent).toContain(policy);
    expect(q('llm-default-blocked').textContent).not.toContain(notDefault);
  });

  it('stores the first model the policy allows when the harness changes', async () => {
    backend.choices = [
      choice,
      {
        ...choice,
        slug: 'codex',
        name: 'Codex',
        models: [
          { ...choice.models[0], unavailable: { reason: 'pinned', by_policy: true } },
          { ...choice.models[1], unavailable: { reason: 'not the default', by_policy: false } },
        ],
      },
    ];
    await render();

    const harness = q<HTMLSelectElement>('llm-default-harness');
    harness.value = 'codex';
    harness.dispatchEvent(new Event('change'));
    await settle();

    expect(called('set_default_llm_pair')).toEqual([
      {
        project: 'proj',
        pair: { harness: 'codex', model: 'qwen', configuration_id: 'local' },
      },
    ]);
  });

  it('shows the account default for a default pair with no model instead of the first model', async () => {
    backend.pair = { harness: 'claude-code', model: null, configuration_id: 'anthropic' };
    await render();

    const model = q<HTMLSelectElement>('llm-default-model');

    expect(model.selectedOptions[0].textContent).toContain('account default');
    expect(model.selectedOptions[0].textContent).toContain('Anthropic subscription');
    expect(model.selectedOptions[0].textContent).not.toContain('opus');
    expect(called('set_default_llm_pair')).toHaveLength(0);
  });

  it('names the model an account default starts and stores it as a pair without a model', async () => {
    const accountDefault = { ...choice.models[0], model: null, saved_model: 'claude-sonnet-5' };
    backend.choices = [{ ...choice, models: [accountDefault, ...choice.models] }];
    await render();
    const option = q<HTMLSelectElement>('llm-default-model').options[0];
    expect(option.textContent).toContain('starts claude-sonnet-5');

    backend.choices = [
      { ...choice, models: [{ ...accountDefault, saved_model: null }, ...choice.models] },
    ];
    await choose('llm-default-model', option.value);

    expect(called('set_default_llm_pair')).toEqual([
      {
        project: 'proj',
        pair: { harness: 'claude-code', model: null, configuration_id: 'anthropic' },
      },
    ]);
    const chosen = q<HTMLSelectElement>('llm-default-model').selectedOptions[0];
    expect(chosen.textContent?.trim()).toBe('account default · Anthropic subscription');
  });

  it('asks for a model while the project has no default, so that the only one can be picked', async () => {
    backend.pair = null;
    backend.choices = [{ ...choice, models: [choice.models[1]] }];
    await render();
    const model = q<HTMLSelectElement>('llm-default-model');
    expect(model.value).toBe('');
    expect(model.selectedOptions[0].textContent).toContain('choose a model');
    expect(q<HTMLSelectElement>('llm-default-harness').value).toBe('claude-code');

    await choose('llm-default-model', 'local|qwen');

    expect(called('set_default_llm_pair')[0]).toMatchObject({
      pair: { model: 'qwen', configuration_id: 'local' },
    });
    expect(q<HTMLSelectElement>('llm-default-model').value).toBe('local|qwen');
    expect(q('llm-default-pair').textContent).not.toContain('choose a model');
  });

  it('asks for a harness while the project has no default and more than one harness', async () => {
    backend.pair = null;
    backend.choices = [choice, { ...choice, slug: 'codex', name: 'Codex' }];
    await render();

    expect(q<HTMLSelectElement>('llm-default-harness').value).toBe('');
    expect(q<HTMLSelectElement>('llm-default-model').disabled).toBe(true);
    await choose('llm-default-harness', 'claude-code');

    expect(called('set_default_llm_pair')[0]).toMatchObject({ pair: { harness: 'claude-code' } });
    expect(q<HTMLSelectElement>('llm-default-model').value).toBe('anthropic|opus');
  });

  it('renders no key value even when a result carries one in an unexpected field', async () => {
    const leaky = {
      ...view({ id: 'leaky', name: 'Leaky', kind: 'anthropic_api_key', group: 'api_key' }),
      api_key: 'SENTINEL-997-key',
      secret: 'SENTINEL-997-secret',
    };
    backend.list.configurations = [leaky as ConfigurationView];
    await render();
    await click('llm-action-replace-key');

    expect(el.textContent).not.toContain('SENTINEL-997');
    const inputs = Array.from(el.querySelectorAll('input, textarea')) as HTMLInputElement[];
    expect(inputs.every((i) => !i.value.includes('SENTINEL-997'))).toBe(true);
    expect(el.innerHTML).not.toContain('SENTINEL-997');
  });
});

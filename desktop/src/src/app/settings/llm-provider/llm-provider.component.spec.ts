import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest';
import { ComponentFixture, TestBed } from '@angular/core/testing';
import { LlmProviderComponent } from './llm-provider.component';
import { OauthCompletionWatcher } from './oauth-completion-watcher';
import { TauriService } from '../../services/tauri.service';
import { ProjectStateService, type AuthStatusResponse } from '../../services/project-state.service';
import { AnthropicModelsService } from '../../services/anthropic-models.service';
import { ChatStateService } from '../../services/chat-state.service';
import { LoggerService } from '../../services/logger.service';
import { SettingsDirtyService } from '../settings-dirty.service';
import { type LlmProviderEntry } from '../../models/llm';
import { MockTauriService } from '../../testing/mock-tauri.service';
import { createDeferred, type Deferred } from '../../testing/deferred';
import { makeMockLogger } from '../../testing/mock-logger';

const DEFAULT_BASE_URLS: Record<string, string> = {
  ollama: 'http://host.docker.internal:11434',
  lmstudio: 'http://host.docker.internal:1234',
  llamacpp: 'http://host.docker.internal:8080',
};

async function flushMicrotasks(cycles = 10): Promise<void> {
  for (let i = 0; i < cycles; i++) {
    await Promise.resolve();
  }
}

const TEST_ANTHROPIC_MODELS = [
  {
    id: 'claude-fable-5',
    family: 'Fable 5',
    context_tokens: 1_000_000,
    latest: true,
    premium: true,
    effort_levels: ['low', 'medium', 'high', 'xhigh', 'max'],
    default_effort: 'high',
  },
  {
    id: 'claude-opus-4-8',
    family: 'Opus 4.8',
    context_tokens: 1_000_000,
    latest: true,
    premium: true,
    effort_levels: ['low', 'medium', 'high', 'xhigh', 'max'],
    default_effort: 'high',
  },
  {
    id: 'claude-sonnet-4-6',
    family: 'Sonnet 4.6',
    context_tokens: 1_000_000,
    latest: true,
    premium: false,
    effort_levels: ['low', 'medium', 'high', 'max'],
    default_effort: 'high',
  },
  {
    id: 'claude-haiku-4-5',
    family: 'Haiku 4.5',
    context_tokens: 200_000,
    latest: true,
    premium: false,
    effort_levels: [],
    default_effort: null,
  },
  {
    id: 'claude-opus-4-7',
    family: 'Opus 4.7',
    context_tokens: 1_000_000,
    latest: false,
    premium: true,
    effort_levels: ['low', 'medium', 'high', 'xhigh', 'max'],
    default_effort: 'xhigh',
  },
  {
    id: 'claude-opus-4-6',
    family: 'Opus 4.6',
    context_tokens: 1_000_000,
    latest: false,
    premium: true,
    effort_levels: ['low', 'medium', 'high', 'max'],
    default_effort: 'high',
  },
];

function setupMockTauri(mockTauri: MockTauriService, provider = 'anthropic'): void {
  mockTauri.invokeHandler = async (cmd: string, args?: Record<string, unknown>) => {
    switch (cmd) {
      case 'get_llm_config':
        return {
          provider,
          model: null,
          base_url: null,
          default_base_url: DEFAULT_BASE_URLS[provider] ?? null,
        };
      case 'get_default_base_url':
        return DEFAULT_BASE_URLS[(args?.['provider'] as string) ?? ''] ?? null;
      case 'list_anthropic_models':
        return TEST_ANTHROPIC_MODELS;
      case 'update_llm_config':
        return undefined;
      case 'discover_llm_models':
        return { models: [{ id: 'llama3.3' }] };
      default:
        return undefined;
    }
  };
}

describe('LlmProviderComponent', () => {
  let component: LlmProviderComponent;
  let fixture: ComponentFixture<LlmProviderComponent>;
  let mockTauri: MockTauriService;
  let mockLogger: ReturnType<typeof makeMockLogger>;

  beforeEach(async () => {
    mockTauri = new MockTauriService();
    mockLogger = makeMockLogger();
    setupMockTauri(mockTauri);

    await TestBed.configureTestingModule({
      imports: [LlmProviderComponent],
      providers: [
        { provide: TauriService, useValue: mockTauri },
        { provide: LoggerService, useValue: mockLogger },
      ],
    }).compileComponents();

    TestBed.inject(AnthropicModelsService).resetForTesting();

    fixture = TestBed.createComponent(LlmProviderComponent);
    component = fixture.componentInstance;
  });

  afterEach(() => {
    fixture?.destroy();
  });

  it('should create', () => {
    expect(component).toBeTruthy();
  });

  it('has correct default values', () => {
    expect(component.provider()).toBe('anthropic');
    expect(component.model()).toBe('');
    expect(component.baseUrl()).toBe('');
    expect(component.saving()).toBe(false);
    expect(component.saved()).toBe(false);
  });

  it('loads config on init (legacy `ollama` auto-migrates to `local` with banner)', async () => {
    mockTauri.invokeHandler = async (cmd: string) => {
      switch (cmd) {
        case 'get_llm_config':
          return {
            provider: 'ollama',
            model: 'llama3.3',
            base_url: 'http://localhost:11434',
            default_base_url: 'http://host.docker.internal:11434',
          };
        default:
          return undefined;
      }
    };

    component.ngOnInit();
    await fixture.whenStable();

    expect(component.provider()).toBe('local');
    expect(component.legacyMigrationProvider()).toBe('ollama');
    expect(component.provider()).not.toBe('ollama');
    expect(component.model()).toBe('llama3.3');
    expect(component.baseUrl()).toBe('http://localhost:11434');
    expect(component.defaultBaseUrl()).toBe('http://host.docker.internal:11434');
  });

  it('emits providerChange on load', async () => {
    const spy = vi.fn();
    component.providerChange.subscribe(spy);

    component.ngOnInit();
    await fixture.whenStable();

    expect(spy).toHaveBeenCalledWith('anthropic');
  });

  it('logs a real backend error during loadConfig via the logger', async () => {
    mockTauri.invokeHandler = async (cmd: string) => {
      if (cmd === 'get_llm_config') throw new Error('backend serialization broke');
      return undefined;
    };

    component.ngOnInit();
    await flushMicrotasks();

    expect(mockLogger.error).toHaveBeenCalledWith(
      expect.stringContaining('backend serialization broke')
    );
  });

  it('stays silent during loadConfig in browser dev mode (not-in-tauri error)', async () => {
    mockTauri.invokeHandler = async (cmd: string) => {
      if (cmd === 'get_llm_config') throw new Error('window.__TAURI__ invoke unavailable');
      return undefined;
    };

    component.ngOnInit();
    await flushMicrotasks();

    expect(mockLogger.error).not.toHaveBeenCalled();
  });

  it('a loadConfig error still settles the initial-load join (no permanently-dirty Save)', async () => {
    mockTauri.invokeHandler = async (cmd: string) => {
      if (cmd === 'get_llm_config') throw new Error('backend unavailable');
      if (cmd === 'get_auth_status')
        return {
          api_key_configured: false,
          oauth_authenticated: true,
          needs_anthropic_auth: true,
          provider_configured: true,
        };
      return undefined;
    };
    fixture.componentRef.setInput('activeProject', 'proj');
    component.ngOnInit();
    await flushMicrotasks();
    fixture.detectChanges();

    const btn = fixture.nativeElement.querySelector('[data-testid="settings-llm-save"]');
    expect(btn.disabled).toBe(true);
  });

  it('emits providerChange when provider selection changes', async () => {
    const spy = vi.fn();
    component.providerChange.subscribe(spy);

    component.provider.set('ollama');
    await component.onProviderChange();

    expect(spy).toHaveBeenCalledWith('ollama');
  });

  it('saves config and sets saved flag', async () => {
    component.provider.set('ollama');
    component.model.set('llama3.3');
    component.baseUrl.set('http://localhost:11434');

    let invokedArgs: Record<string, unknown> = {};
    mockTauri.invokeHandler = async (cmd: string, args?: Record<string, unknown>) => {
      if (cmd === 'update_llm_config') {
        invokedArgs = args ?? {};
        return undefined;
      }
      if (cmd === 'discover_llm_models') {
        return { models: [{ id: 'llama3.3' }] };
      }
      return undefined;
    };

    await component.saveConfig();

    const update = invokedArgs['update'] as Record<string, unknown>;
    expect(update['provider']).toBe('ollama');
    expect(update['model']).toBe('llama3.3');
    expect(update['base_url']).toBe('http://localhost:11434');
    expect(component.saved()).toBe(true);
    expect(component.saving()).toBe(false);
  });

  it('a save already in flight is not started twice (single-flight)', async () => {
    component.provider.set('ollama');
    component.model.set('llama3.3');
    component.baseUrl.set('http://localhost:11434');

    let calls = 0;
    const previous = mockTauri.invokeHandler;
    mockTauri.invokeHandler = async (cmd: string, args?: Record<string, unknown>) => {
      if (cmd === 'update_llm_config') calls += 1;
      return previous ? previous(cmd, args) : undefined;
    };

    const p1 = component.saveConfig();
    const p2 = component.saveConfig();
    await Promise.all([p1, p2]);

    expect(calls).toBe(1);
  });

  it('onOAuthDone awaits an in-flight save and then runs its own forced save (SPEED-637)', async () => {
    fixture.componentRef.setInput('activeProject', 'proj');
    component.model.set('claude-opus-4-8');

    const firstSave = createDeferred();
    let updateCalls = 0;
    let firstSettled = false;
    let secondStartedAfterFirst = false;
    mockTauri.invokeHandler = async (cmd: string) => {
      if (cmd === 'update_llm_config') {
        updateCalls += 1;
        if (updateCalls === 1) {
          await firstSave.promise;
          return undefined;
        }
        secondStartedAfterFirst = firstSettled;
        return undefined;
      }
      if (cmd === 'get_auth_status')
        return {
          api_key_configured: false,
          oauth_authenticated: true,
          needs_anthropic_auth: false,
          provider_configured: true,
        };
      return undefined;
    };

    const inFlight = component.saveConfig();
    const oauthDone = component.onOAuthDone(true);
    await flushMicrotasks();
    expect(updateCalls).toBe(1);

    firstSettled = true;
    firstSave.resolve();
    await Promise.all([inFlight, oauthDone]);

    expect(updateCalls).toBe(2);
    expect(secondStartedAfterFirst).toBe(true);
  });

  it('emits error on save failure', async () => {
    const errorSpy = vi.fn();
    component.errorOccurred.subscribe(errorSpy);

    mockTauri.invokeHandler = async (cmd: string) => {
      if (cmd === 'update_llm_config') {
        throw new Error('save failed');
      }
      return undefined;
    };

    await component.saveConfig();

    expect(errorSpy).toHaveBeenCalledWith('save failed');
    expect(component.saving()).toBe(false);
    expect(component.saved()).toBe(false);
  });

  it('emits providerChange on successful save', async () => {
    const spy = vi.fn();
    component.providerChange.subscribe(spy);
    component.provider.set('ollama');
    component.model.set('llama3.3');
    component.baseUrl.set('http://localhost:11434');

    await component.saveConfig();

    expect(spy).toHaveBeenCalledWith('ollama');
  });

  it('requests container restart on successful save', async () => {
    const projectState = TestBed.inject(ProjectStateService);
    projectState.needsRestart = false;
    projectState.status.set('ready');
    component.provider.set('ollama');
    component.model.set('llama3.3');
    component.baseUrl.set('http://localhost:11434');

    await component.saveConfig();

    expect(projectState.needsRestart).toBe(true);
  });

  it('does not request restart when save fails', async () => {
    const projectState = TestBed.inject(ProjectStateService);
    projectState.needsRestart = false;
    mockTauri.invokeHandler = async (cmd: string) => {
      if (cmd === 'update_llm_config') {
        throw new Error('save failed');
      }
      return undefined;
    };

    await component.saveConfig();

    expect(projectState.needsRestart).toBe(false);
  });

  it('starts containers (not just restart) when the project had no provider', async () => {
    const projectState = TestBed.inject(ProjectStateService);
    projectState.status.set('no_provider');
    projectState.needsRestart = false;
    const ensureSpy = vi.spyOn(projectState, 'ensureContainersRunning').mockResolvedValue();
    component.provider.set('ollama');
    component.model.set('llama3.3');
    component.baseUrl.set('http://localhost:11434');

    await component.saveConfig();

    expect(ensureSpy).toHaveBeenCalled();
    expect(projectState.needsRestart).toBe(false);
  });

  it('sends null for empty optional fields', async () => {
    let invokedArgs: Record<string, unknown> = {};
    mockTauri.invokeHandler = async (cmd: string, args?: Record<string, unknown>) => {
      if (cmd === 'update_llm_config') {
        invokedArgs = args ?? {};
        return undefined;
      }
      return undefined;
    };

    component.provider.set('anthropic');
    component.model.set('');
    component.baseUrl.set('');

    await component.saveConfig();

    const update = invokedArgs['update'] as Record<string, unknown>;
    expect(update['model']).toBeNull();
    expect(update['base_url']).toBeNull();
    expect(update['apiKeyEnv']).toBeUndefined();
  });

  it('leaves the running stack alone when the app has left the project the form saved', async () => {
    fixture.componentRef.setInput('activeProject', 'proj-from-input');
    const projectState = TestBed.inject(ProjectStateService);
    projectState.activeProject.set('other-project');
    projectState.status.set('ready');
    const restart = vi.spyOn(projectState, 'requestRestart');
    const calls: string[] = [];
    mockTauri.invokeHandler = async (cmd: string) => {
      calls.push(cmd);
      return undefined;
    };

    component.provider.set('anthropic');
    component.model.set('');
    component['loadedActiveKey'] = component['computeActiveKey'](
      'anthropic',
      null,
      component['buildProviderSet'](false)
    );

    await component.saveConfig();

    expect(calls).toContain('update_llm_config');
    expect(calls).not.toContain('restart_llm_proxy');
    expect(restart).not.toHaveBeenCalled();
  });

  it('writes provider keys before the config and aborts the config on key failure', async () => {
    const errorSpy = vi.fn();
    component.errorOccurred.subscribe(errorSpy);

    const calls: string[] = [];
    mockTauri.invokeHandler = async (cmd: string) => {
      calls.push(cmd);
      if (cmd === 'set_llm_provider_key') {
        throw new Error('key write failed');
      }
      return undefined;
    };

    const row = component.extraProviders().find((r) => r.id === 'openrouter');
    expect(row).toBeDefined();
    row!.keyInput = 'sk-or-test';
    row!.keyTouched = true;

    await component.saveConfig();

    expect(calls).toContain('set_llm_provider_key');
    expect(calls).not.toContain('update_llm_config');
    expect(errorSpy).toHaveBeenCalledWith('key write failed');
    expect(component.saved()).toBe(false);
    expect(row!.keyTouched).toBe(true);
    expect(row!.keyInput).toBe('sk-or-test');
  });

  describe('resolveContextTokensForSave (via saveConfig payload)', () => {
    async function captureUpdate(): Promise<Record<string, unknown>> {
      let captured: Record<string, unknown> = {};
      const prevHandler = mockTauri.invokeHandler;
      mockTauri.invokeHandler = async (cmd: string, args?: Record<string, unknown>) => {
        if (cmd === 'update_llm_config') {
          captured = (args?.['update'] as Record<string, unknown>) ?? {};
          return undefined;
        }
        return prevHandler(cmd, args);
      };
      await component.saveConfig();
      return captured;
    }

    it('sends null context_tokens for anthropic (no model control writes it)', async () => {
      component.provider.set('anthropic');
      const update = await captureUpdate();
      expect(update['context_tokens']).toBeNull();
    });

    it('sends the loadedLocalContextTokens value for local providers', async () => {
      const cmp = component as unknown as {
        loadedLocalContextTokens: number | null;
        loadedLocalEntry: LlmProviderEntry | null;
      };
      cmp.loadedLocalContextTokens = 16_384;
      cmp.loadedLocalEntry = {
        id: 'local',
        kind: 'local',
        base_url: 'http://localhost:11434',
        model: 'llama3.3',
        has_api_key: false,
        context_tokens: 16_384,
        has_custom_headers: false,
      };
      component.provider.set('ollama');
      component.baseUrl.set('http://localhost:11434');
      const update = await captureUpdate();
      expect(update['context_tokens']).toBe(16_384);
    });

    it('sends null context_tokens for local when nothing was loaded', async () => {
      const cmp = component as unknown as { loadedLocalEntry: LlmProviderEntry | null };
      cmp.loadedLocalEntry = {
        id: 'local',
        kind: 'local',
        base_url: 'http://localhost:11434',
        model: 'llama3.3',
        has_api_key: false,
        context_tokens: null,
        has_custom_headers: false,
      };
      component.provider.set('ollama');
      component.baseUrl.set('http://localhost:11434');
      const update = await captureUpdate();
      expect(update['context_tokens']).toBeNull();
    });
  });

  it('refreshes ChatStateService cache after a successful save', async () => {
    const chatState = TestBed.inject(ChatStateService);
    const refreshSpy = vi.spyOn(chatState, 'refreshLlmConfigCacheAll').mockResolvedValue();
    component.provider.set('ollama');
    component.model.set('llama3.3');
    component.baseUrl.set('http://localhost:11434');
    await component.saveConfig();
    expect(refreshSpy).toHaveBeenCalledTimes(1);
  });

  it('does not refresh ChatStateService cache when save fails', async () => {
    const chatState = TestBed.inject(ChatStateService);
    const refreshSpy = vi.spyOn(chatState, 'refreshLlmConfigCacheAll').mockResolvedValue();
    mockTauri.invokeHandler = async (cmd: string) => {
      if (cmd === 'update_llm_config') throw new Error('save failed');
      return undefined;
    };
    component.provider.set('ollama');
    component.model.set('llama3.3');
    await component.saveConfig();
    expect(refreshSpy).not.toHaveBeenCalled();
  });

  it('refreshes every open tab, not only the active one, so a background tab does not keep a stale provider cache', async () => {
    const chatState = TestBed.inject(ChatStateService);
    const tabA = chatState.activeTabId();
    const tabB = await chatState.openTab();
    chatState.activateTab(tabA);
    const storeA = chatState.tabs().get(tabA);
    const storeB = chatState.tabs().get(tabB);
    if (!storeA || !storeB) throw new Error('expected both tabs to have a store');
    const refreshA = vi.spyOn(storeA, 'refreshLlmConfigCache');
    const refreshB = vi.spyOn(storeB, 'refreshLlmConfigCache');

    component.provider.set('ollama');
    component.model.set('llama3.3');
    component.baseUrl.set('http://localhost:11434');
    await component.saveConfig();

    expect(refreshA).toHaveBeenCalledTimes(1);
    expect(refreshB).toHaveBeenCalledTimes(1);
  });

  it('renders two provider cards (anthropic + local) in a radiogroup', async () => {
    component.ngOnInit();
    await fixture.whenStable();
    fixture.detectChanges();

    const cards = fixture.nativeElement.querySelectorAll('[data-testid^="settings-llm-provider-"]');
    expect(cards.length).toBe(2);
    const ids = Array.from(cards).map((c) =>
      (c as HTMLElement).getAttribute('data-testid')?.replace('settings-llm-provider-', '')
    );
    expect(ids).toEqual(['anthropic', 'local']);
  });

  it('marks the active provider card with aria-checked=true', async () => {
    component.provider.set('anthropic');
    fixture.changeDetectorRef.markForCheck();
    fixture.detectChanges();

    const anthropicCard = fixture.nativeElement.querySelector(
      '[data-testid="settings-llm-provider-anthropic"]'
    );
    const localCard = fixture.nativeElement.querySelector(
      '[data-testid="settings-llm-provider-local"]'
    );
    expect(anthropicCard.getAttribute('aria-checked')).toBe('true');
    expect(localCard.getAttribute('aria-checked')).toBe('false');
  });

  it('renders no model selector for the anthropic provider (no base_url field either)', async () => {
    component.provider.set('anthropic');
    component.selectedTarget.set('anthropic');
    component.ngOnInit();
    await fixture.whenStable();
    fixture.changeDetectorRef.markForCheck();
    fixture.detectChanges();

    const baseUrlInput = fixture.nativeElement.querySelector(
      '[data-testid="settings-llm-base-url"]'
    );
    expect(baseUrlInput).toBeNull();

    const modelEl = fixture.nativeElement.querySelector('[data-testid="settings-llm-model"]');
    expect(modelEl).toBeNull();
  });

  it('never sends a model for the anthropic provider on save', async () => {
    component.selectedTarget.set('anthropic');
    component.provider.set('anthropic');
    component.apiKeyConfigured.set(true);
    let captured: Record<string, unknown> | null = null;
    mockTauri.invokeHandler = async (cmd: string, args?: Record<string, unknown>) => {
      if (cmd === 'update_llm_config') captured = args?.['update'] as Record<string, unknown>;
      return undefined;
    };
    fixture.detectChanges();
    await component.saveConfig();

    expect(captured).not.toBeNull();
    const update = captured!;
    expect(update['model']).toBeNull();
    const providers = update['providers'] as Array<Record<string, unknown>>;
    const anthropicEntry = providers.find((p) => p['id'] === 'anthropic');
    expect(anthropicEntry?.['model']).toBeNull();
  });

  it('openrouter_discover_disabled_without_key', () => {
    const row = component.extraProviders().find((p) => p.id === 'openrouter');
    expect(row).toBeTruthy();
    component.selectExtraProvider(row!);
    component.onExtraKeyInput(row!, '');
    fixture.detectChanges();
    const sel = '[data-testid="settings-llm-extra-refresh-openrouter"]';
    expect(fixture.nativeElement.querySelector(sel).disabled).toBe(true);
  });

  it('openrouter_discover_enabled_with_key', () => {
    const row = component.extraProviders().find((p) => p.id === 'openrouter');
    component.selectExtraProvider(row!);
    component.onExtraKeyInput(row!, 'sk-or-x');
    fixture.detectChanges();
    const sel = '[data-testid="settings-llm-extra-refresh-openrouter"]';
    expect(fixture.nativeElement.querySelector(sel).disabled).toBe(false);
  });

  it('disables_save_for_local_without_model', () => {
    component.provider.set('local');
    component.selectedTarget.set('local');
    component.model.set('');
    fixture.detectChanges();
    const btn = fixture.nativeElement.querySelector('[data-testid="settings-llm-save"]');
    expect(btn.disabled).toBe(true);
  });

  it('enables_save_for_local_with_model', () => {
    component.provider.set('local');
    component.selectedTarget.set('local');
    component.model.set('gemma');
    fixture.detectChanges();
    const btn = fixture.nativeElement.querySelector('[data-testid="settings-llm-save"]');
    expect(btn.disabled).toBe(false);
  });

  it('switching cards back and forth and entering a URL enables Save (server auto-defaults the model)', async () => {
    mockTauri.invokeHandler = async (cmd: string) => {
      switch (cmd) {
        case 'get_llm_config':
          return { provider: 'anthropic', model: null, base_url: null, default_base_url: null };
        case 'get_auth_status':
          return {
            api_key_configured: false,
            oauth_authenticated: false,
            needs_anthropic_auth: false,
            provider_configured: false,
          };
        case 'get_default_base_url':
          return null;
        case 'discover_llm_models':
          return { models: [{ id: 'unsloth/Qwen3.6-35B-A3B' }], messages_endpoint_ok: true };
        default:
          return undefined;
      }
    };
    fixture.componentRef.setInput('activeProject', 'proj');
    component.ngOnInit();
    await flushMicrotasks();

    component.provider.set('local');
    await component.onProviderChange();
    component.provider.set('anthropic');
    await component.onProviderChange();
    component.provider.set('local');
    await component.onProviderChange();
    component.baseUrl.set('http://10.155.3.101:4000');
    fixture.detectChanges();

    const btn = fixture.nativeElement.querySelector('[data-testid="settings-llm-save"]');
    expect(btn.disabled).toBe(false);
  });

  it('enables_save_for_authenticated_anthropic_without_model', () => {
    component.provider.set('anthropic');
    component.selectedTarget.set('anthropic');
    component.model.set('');
    component.oauthAuthenticated.set(true);
    fixture.detectChanges();
    const btn = fixture.nativeElement.querySelector('[data-testid="settings-llm-save"]');
    expect(btn.disabled).toBe(false);
  });

  it('no_op_load_keeps_save_disabled_for_already_connected_anthropic', async () => {
    mockTauri.invokeHandler = async (cmd: string) => {
      switch (cmd) {
        case 'get_llm_config':
          return {
            provider: 'anthropic',
            model: 'claude-sonnet-4-6',
            base_url: null,
            default_base_url: null,
            providers: [{ id: 'anthropic', kind: 'anthropic_oauth', model: 'claude-sonnet-4-6' }],
            active: { provider_id: 'anthropic', model: 'claude-sonnet-4-6' },
          };
        case 'get_auth_status':
          return { api_key_configured: false, oauth_authenticated: true };
        case 'list_anthropic_models':
          return TEST_ANTHROPIC_MODELS;
        default:
          return undefined;
      }
    };

    component.ngOnInit();
    await fixture.whenStable();
    fixture.detectChanges();

    const btn = fixture.nativeElement.querySelector('[data-testid="settings-llm-save"]');
    expect(btn.disabled).toBe(true);
  });

  it('no_op_load_keeps_save_disabled_when_auth_status_resolves_after_config_with_active_project', async () => {
    const pendingAuthStatus = createDeferred<AuthStatusResponse>();
    mockTauri.invokeHandler = async (cmd: string) => {
      switch (cmd) {
        case 'get_llm_config':
          return {
            provider: 'anthropic',
            model: 'claude-sonnet-4-6',
            base_url: null,
            default_base_url: null,
            providers: [{ id: 'anthropic', kind: 'anthropic_oauth', model: 'claude-sonnet-4-6' }],
            active: { provider_id: 'anthropic', model: 'claude-sonnet-4-6' },
          };
        case 'get_auth_status':
          return pendingAuthStatus.promise;
        case 'list_anthropic_models':
          return TEST_ANTHROPIC_MODELS;
        default:
          return undefined;
      }
    };

    fixture.componentRef.setInput('activeProject', 'proj');
    fixture.detectChanges();
    await flushMicrotasks();

    pendingAuthStatus.resolve({
      api_key_configured: false,
      oauth_authenticated: true,
      needs_anthropic_auth: false,
      provider_configured: true,
    });
    await flushMicrotasks();
    fixture.detectChanges();

    expect(component.oauthAuthenticated()).toBe(true);
    const btn = fixture.nativeElement.querySelector('[data-testid="settings-llm-save"]');
    expect(btn.disabled).toBe(true);
  });

  it('editing_the_anthropic_model_enables_save', async () => {
    mockTauri.invokeHandler = async (cmd: string) => {
      switch (cmd) {
        case 'get_llm_config':
          return {
            provider: 'anthropic',
            model: 'claude-sonnet-4-6',
            base_url: null,
            default_base_url: null,
            providers: [{ id: 'anthropic', kind: 'anthropic_oauth', model: 'claude-sonnet-4-6' }],
            active: { provider_id: 'anthropic', model: 'claude-sonnet-4-6' },
          };
        case 'get_auth_status':
          return { api_key_configured: false, oauth_authenticated: true };
        case 'list_anthropic_models':
          return TEST_ANTHROPIC_MODELS;
        default:
          return undefined;
      }
    };

    fixture.componentRef.setInput('activeProject', 'proj');
    component.ngOnInit();
    await fixture.whenStable();
    fixture.detectChanges();
    expect(component.oauthAuthenticated()).toBe(true);
    expect(fixture.nativeElement.querySelector('[data-testid="settings-llm-save"]').disabled).toBe(
      true
    );

    component.model.set('claude-opus-4-8');
    fixture.detectChanges();

    const btn = fixture.nativeElement.querySelector('[data-testid="settings-llm-save"]');
    expect(btn.disabled).toBe(false);
  });

  it('switching_auth_method_tab_enables_save', async () => {
    mockTauri.invokeHandler = async (cmd: string) => {
      switch (cmd) {
        case 'get_llm_config':
          return {
            provider: 'anthropic',
            model: 'claude-sonnet-4-6',
            base_url: null,
            default_base_url: null,
            providers: [{ id: 'anthropic', kind: 'anthropic_oauth', model: 'claude-sonnet-4-6' }],
            active: { provider_id: 'anthropic', model: 'claude-sonnet-4-6' },
          };
        case 'get_auth_status':
          return { api_key_configured: false, oauth_authenticated: true };
        case 'list_anthropic_models':
          return TEST_ANTHROPIC_MODELS;
        default:
          return undefined;
      }
    };

    fixture.componentRef.setInput('activeProject', 'proj');
    component.ngOnInit();
    await fixture.whenStable();
    fixture.detectChanges();
    expect(component.oauthAuthenticated()).toBe(true);
    expect(fixture.nativeElement.querySelector('[data-testid="settings-llm-save"]').disabled).toBe(
      true
    );

    component.authMethod.set('api_key');
    fixture.detectChanges();

    const btn = fixture.nativeElement.querySelector('[data-testid="settings-llm-save"]');
    expect(btn.disabled).toBe(false);
  });

  it('shows_logout_not_login_when_oauth_authenticated', () => {
    fixture.componentRef.setInput('activeProject', 'proj');
    fixture.detectChanges();
    component.provider.set('anthropic');
    component.selectedTarget.set('anthropic');
    component.authMethod.set('oauth');
    component.oauthAuthenticated.set(true);
    fixture.detectChanges();
    expect(
      fixture.nativeElement.querySelector('[data-testid="settings-oauth-logout"]')
    ).toBeTruthy();
    expect(fixture.nativeElement.querySelector('app-auth-terminal')).toBeFalsy();
  });

  it('shows_login_not_logout_when_not_authenticated', () => {
    fixture.componentRef.setInput('activeProject', 'proj');
    fixture.detectChanges();
    component.provider.set('anthropic');
    component.selectedTarget.set('anthropic');
    component.authMethod.set('oauth');
    component.oauthAuthenticated.set(false);
    component.oauthSignIn.set('none');
    fixture.detectChanges();
    expect(
      fixture.nativeElement.querySelector('[data-testid="settings-oauth-logout"]')
    ).toBeFalsy();
    expect(fixture.nativeElement.querySelector('app-auth-terminal')).toBeTruthy();
  });

  it('shows_logout_not_login_when_oauth_sign_in_saved_unverified', () => {
    fixture.componentRef.setInput('activeProject', 'proj');
    fixture.detectChanges();
    component.provider.set('anthropic');
    component.selectedTarget.set('anthropic');
    component.authMethod.set('oauth');
    component.oauthAuthenticated.set(false);
    component.oauthSignIn.set('saved_unverified');
    fixture.detectChanges();
    expect(
      fixture.nativeElement.querySelector('[data-testid="settings-oauth-logout"]')
    ).toBeTruthy();
    expect(fixture.nativeElement.querySelector('app-auth-terminal')).toBeFalsy();
  });

  it('logout_button_invokes_anthropic_logout_clears_provider_and_reloads_status', async () => {
    const calls: string[] = [];
    let loggedOut = false;
    const prev = mockTauri.invokeHandler;
    mockTauri.invokeHandler = async (cmd: string, args?: Record<string, unknown>) => {
      calls.push(cmd);
      if (cmd === 'anthropic_logout') {
        loggedOut = true;
        return undefined;
      }
      if (cmd === 'clear_active_llm_provider') return undefined;
      if (cmd === 'get_auth_status')
        return {
          api_key_configured: false,
          oauth_authenticated: !loggedOut,
          needs_anthropic_auth: true,
          provider_configured: !loggedOut,
        };
      return prev(cmd, args);
    };
    fixture.componentRef.setInput('activeProject', 'proj');
    component.provider.set('anthropic');
    component.selectedTarget.set('anthropic');
    component.authMethod.set('oauth');
    component.ngOnInit();
    await fixture.whenStable();
    fixture.detectChanges();
    calls.length = 0;
    const btn = fixture.nativeElement.querySelector('[data-testid="settings-oauth-logout"]');
    btn.click();
    await fixture.whenStable();
    expect(calls).toContain('anthropic_logout');
    expect(calls).toContain('clear_active_llm_provider');
    expect(calls).toContain('get_auth_status');
    expect(calls.indexOf('anthropic_logout')).toBeLessThan(
      calls.indexOf('clear_active_llm_provider')
    );
    expect(calls.indexOf('clear_active_llm_provider')).toBeLessThan(
      calls.indexOf('get_auth_status')
    );
  });

  it('logout forces no_provider even from a live ready chat session', async () => {
    mockTauri.invokeHandler = async (cmd: string) => {
      if (cmd === 'anthropic_logout') return undefined;
      if (cmd === 'clear_active_llm_provider') return undefined;
      if (cmd === 'get_auth_status')
        return {
          api_key_configured: false,
          oauth_authenticated: false,
          needs_anthropic_auth: true,
          provider_configured: false,
        };
      return undefined;
    };
    fixture.componentRef.setInput('activeProject', 'proj');
    TestBed.inject(ProjectStateService).activeProject.set('proj');
    const projectState = TestBed.inject(ProjectStateService);
    projectState.status.set('ready');

    await component.anthropicLogout('proj');

    expect(projectState.status()).toBe('no_provider');
  });

  it('logout clears the provider of the project it signed out', async () => {
    const cleared: unknown[] = [];
    mockTauri.invokeHandler = async (cmd: string, args?: Record<string, unknown>) => {
      if (cmd === 'clear_active_llm_provider') cleared.push(args?.['project']);
      if (cmd === 'get_auth_status')
        return { api_key_configured: false, oauth_authenticated: false };
      return undefined;
    };
    fixture.componentRef.setInput('activeProject', 'proj');

    await component.anthropicLogout('proj');

    expect(cleared).toEqual(['proj']);
  });

  it('a logout finishing after the app left its project leaves the app status alone', async () => {
    mockTauri.invokeHandler = async (cmd: string) =>
      cmd === 'get_auth_status'
        ? { api_key_configured: false, oauth_authenticated: false }
        : undefined;
    fixture.componentRef.setInput('activeProject', 'proj');
    const projectState = TestBed.inject(ProjectStateService);
    projectState.activeProject.set('other-project');
    projectState.status.set('ready');

    await component.anthropicLogout('proj');

    expect(projectState.status()).toBe('ready');
  });

  it('loads the config and tests the local server for the project it was built for', async () => {
    const loads: unknown[] = [];
    const probes: unknown[] = [];
    mockTauri.invokeHandler = async (cmd: string, args?: Record<string, unknown>) => {
      if (cmd === 'get_llm_config') {
        loads.push(args?.['project']);
        return { provider: 'anthropic', model: null, base_url: null, default_base_url: null };
      }
      if (cmd === 'discover_llm_models') {
        probes.push((args?.['args'] as Record<string, unknown>)['project']);
        return { models: [{ id: 'llama3.3' }], messages_endpoint_ok: true };
      }
      return undefined;
    };
    fixture.componentRef.setInput('activeProject', 'proj');
    component.ngOnInit();
    await fixture.whenStable();
    component.provider.set('local');
    component.baseUrl.set('http://localhost:11434');

    await component.discoverModels(false);

    expect(new Set(loads)).toEqual(new Set(['proj']));
    expect(probes).toEqual(['proj']);
  });

  it('onOAuthDone_success_selects_anthropic_and_saves', async () => {
    const calls: string[] = [];
    const prev = mockTauri.invokeHandler;
    mockTauri.invokeHandler = async (cmd: string, args?: Record<string, unknown>) => {
      calls.push(cmd);
      if (cmd === 'get_auth_status')
        return {
          api_key_configured: false,
          oauth_authenticated: true,
          needs_anthropic_auth: true,
          provider_configured: true,
        };
      if (cmd === 'update_llm_config') return undefined;
      return prev(cmd, args);
    };
    fixture.componentRef.setInput('activeProject', 'proj');
    component.provider.set('local');
    component.selectedTarget.set('local');

    await component.onOAuthDone(true);

    expect(component.selectedTarget()).toBe('anthropic');
    expect(calls).toContain('update_llm_config');
  });

  it('onOAuthDone_saves_and_forces_full_restart_even_when_already_on_anthropic_card', async () => {
    const projectState = TestBed.inject(ProjectStateService);
    projectState.needsRestart = false;
    projectState.status.set('ready');
    const restartSpy = vi.spyOn(projectState, 'requestRestart');
    const calls: string[] = [];
    const prev = mockTauri.invokeHandler;
    mockTauri.invokeHandler = async (cmd: string, args?: Record<string, unknown>) => {
      calls.push(cmd);
      if (cmd === 'get_auth_status')
        return {
          api_key_configured: false,
          oauth_authenticated: true,
          needs_anthropic_auth: true,
          provider_configured: true,
        };
      if (cmd === 'update_llm_config') return undefined;
      return prev(cmd, args);
    };
    fixture.componentRef.setInput('activeProject', 'proj');
    TestBed.inject(ProjectStateService).activeProject.set('proj');
    component.provider.set('anthropic');
    component.selectedTarget.set('anthropic');

    await component.onOAuthDone(true);

    expect(component.selectedTarget()).toBe('anthropic');
    expect(calls).toContain('update_llm_config');
    expect(restartSpy).toHaveBeenCalled();
    expect(projectState.needsRestart).toBe(true);
    expect(calls).not.toContain('restart_llm_proxy');
  });

  it('external-terminal login (watcher detects oauth false→true) auto-saves Anthropic', async () => {
    const calls: string[] = [];
    let authenticated = false;
    const prev = mockTauri.invokeHandler;
    mockTauri.invokeHandler = async (cmd: string, args?: Record<string, unknown>) => {
      calls.push(cmd);
      if (cmd === 'get_auth_status')
        return {
          api_key_configured: false,
          oauth_authenticated: authenticated,
          needs_anthropic_auth: true,
          provider_configured: true,
        };
      if (cmd === 'update_llm_config') return undefined;
      return prev(cmd, args);
    };
    fixture.componentRef.setInput('activeProject', 'proj');
    component.ngOnInit();
    await fixture.whenStable();
    expect(component.oauthSignIn()).toBe('none');
    calls.length = 0;

    authenticated = true;
    await fixture.debugElement.injector.get(OauthCompletionWatcher).checkNow();

    expect(component.selectedTarget()).toBe('anthropic');
    expect(calls).toContain('update_llm_config');
  });

  it('watcher probe does not auto-save when already authenticated (no double-save)', async () => {
    const calls: string[] = [];
    const prev = mockTauri.invokeHandler;
    mockTauri.invokeHandler = async (cmd: string, args?: Record<string, unknown>) => {
      calls.push(cmd);
      if (cmd === 'get_auth_status')
        return {
          api_key_configured: false,
          oauth_authenticated: true,
          needs_anthropic_auth: true,
          provider_configured: true,
        };
      return prev(cmd, args);
    };
    fixture.componentRef.setInput('activeProject', 'proj');
    component.oauthAuthenticated.set(true);

    await fixture.debugElement.injector.get(OauthCompletionWatcher).checkNow();

    expect(calls).not.toContain('update_llm_config');
  });

  it('logout restarts the completion poll so a later external re-login is detected', async () => {
    fixture.componentRef.setInput('activeProject', 'proj');
    const watcher = fixture.debugElement.injector.get(OauthCompletionWatcher);
    component.oauthAuthenticated.set(true);
    watcher.stopPoll();
    expect(watcher.isPolling()).toBe(false);

    await component.anthropicLogout('proj');

    expect(watcher.isPolling()).toBe(true);
  });

  it('poll ticks probe only while the Anthropic card is active (context wiring)', () => {
    vi.useFakeTimers();
    try {
      const calls: string[] = [];
      const prev = mockTauri.invokeHandler;
      mockTauri.invokeHandler = async (cmd: string, args?: Record<string, unknown>) => {
        calls.push(cmd);
        return prev(cmd, args);
      };
      fixture.componentRef.setInput('activeProject', 'proj');
      const watcher = fixture.debugElement.injector.get(OauthCompletionWatcher);
      component.oauthAuthenticated.set(false);
      component.provider.set('local');
      component.selectedTarget.set('local');
      watcher.startPoll();

      vi.advanceTimersByTime(1500);
      expect(calls).not.toContain('get_auth_status');

      component.provider.set('anthropic');
      component.selectedTarget.set('anthropic');
      vi.advanceTimersByTime(1500);
      expect(calls).toContain('get_auth_status');
    } finally {
      vi.useRealTimers();
    }
  });

  it('window regaining focus forces an immediate auth check (past poll throttling)', async () => {
    const calls: string[] = [];
    let authenticated = false;
    const prev = mockTauri.invokeHandler;
    mockTauri.invokeHandler = async (cmd: string, args?: Record<string, unknown>) => {
      calls.push(cmd);
      if (cmd === 'get_auth_status')
        return {
          api_key_configured: false,
          oauth_authenticated: authenticated,
          needs_anthropic_auth: true,
          provider_configured: true,
        };
      if (cmd === 'update_llm_config') return undefined;
      return prev(cmd, args);
    };
    fixture.componentRef.setInput('activeProject', 'proj');
    component.ngOnInit();
    await fixture.whenStable();
    expect(component.oauthSignIn()).toBe('none');
    calls.length = 0;

    authenticated = true;
    mockTauri.dispatchEvent('window_focused', undefined);
    await flushMicrotasks();

    expect(calls).toContain('get_auth_status');
    expect(calls).toContain('update_llm_config');
  });

  it('stops probing the sign-in on window focus once destroyed', async () => {
    const calls: string[] = [];
    const prev = mockTauri.invokeHandler;
    mockTauri.invokeHandler = async (cmd: string, args?: Record<string, unknown>) => {
      calls.push(cmd);
      return prev(cmd, args);
    };
    fixture.componentRef.setInput('activeProject', 'proj');
    component.ngOnInit();
    await flushMicrotasks();
    mockTauri.dispatchEvent('window_focused', undefined);
    await flushMicrotasks();
    expect(calls).toContain('get_auth_status');

    component.ngOnDestroy();
    calls.length = 0;
    mockTauri.dispatchEvent('window_focused', undefined);
    await flushMicrotasks();

    expect(calls).not.toContain('get_auth_status');
  });

  it('saves the configuration once when a detected login arrives while probes are slow', async () => {
    const calls: string[] = [];
    const notConfigured: AuthStatusResponse = {
      api_key_configured: false,
      oauth_authenticated: false,
      oauth_sign_in: 'none',
      needs_anthropic_auth: true,
      provider_configured: true,
      status: 'auth_required',
    };
    const verified: AuthStatusResponse = {
      api_key_configured: false,
      oauth_authenticated: true,
      oauth_sign_in: 'verified',
      needs_anthropic_auth: true,
      provider_configured: true,
      status: 'ready',
    };
    let slow = false;
    const pendingAuthStatus: Deferred<AuthStatusResponse>[] = [];
    mockTauri.invokeHandler = async (cmd: string) => {
      calls.push(cmd);
      if (cmd === 'get_llm_config') {
        return { provider: 'anthropic', model: null, base_url: null, default_base_url: null };
      }
      if (cmd === 'get_auth_status') {
        if (!slow) return notConfigured;
        const deferred = createDeferred<AuthStatusResponse>();
        pendingAuthStatus.push(deferred);
        return deferred.promise;
      }
      if (cmd === 'get_auth_command') return "speedwave login --project 'desktop'";
      if (cmd === 'get_platform') return 'macos';
      return undefined;
    };

    vi.useFakeTimers();
    try {
      fixture.componentRef.setInput('activeProject', 'desktop');
      fixture.detectChanges();
      await flushMicrotasks();
      fixture.detectChanges();

      expect(component.oauthSignIn()).toBe('none');
      expect(fixture.nativeElement.querySelector('app-auth-terminal')).toBeTruthy();

      slow = true;
      vi.advanceTimersByTime(3000);
      vi.advanceTimersByTime(1500);
      vi.advanceTimersByTime(3000);
      mockTauri.dispatchEvent('window_focused', undefined);
      vi.advanceTimersByTime(1500);

      expect(pendingAuthStatus.length).toBeGreaterThan(1);

      for (let round = 0; round < 10 && pendingAuthStatus.length > 0; round++) {
        const batch = pendingAuthStatus.splice(0, pendingAuthStatus.length);
        for (const deferred of batch) deferred.resolve(verified);
        await flushMicrotasks();
      }
      fixture.detectChanges();
      await flushMicrotasks();
      fixture.detectChanges();
    } finally {
      vi.useRealTimers();
    }

    expect(calls.filter((c) => c === 'update_llm_config')).toHaveLength(1);
    expect(component.oauthAuthenticated()).toBe(true);
    expect(
      fixture.nativeElement.querySelector('[data-testid="auth-status-value"]')?.textContent
    ).toContain('connected');
  });

  it('onOAuthDone_failure_does_not_save', async () => {
    const calls: string[] = [];
    const prev = mockTauri.invokeHandler;
    mockTauri.invokeHandler = async (cmd: string, args?: Record<string, unknown>) => {
      calls.push(cmd);
      if (cmd === 'get_auth_status')
        return {
          api_key_configured: false,
          oauth_authenticated: false,
          needs_anthropic_auth: true,
          provider_configured: true,
        };
      return prev(cmd, args);
    };
    fixture.componentRef.setInput('activeProject', 'proj');
    component.provider.set('local');
    component.selectedTarget.set('local');

    await component.onOAuthDone(false);

    expect(component.selectedTarget()).toBe('local');
    expect(calls).not.toContain('update_llm_config');
  });

  it('disables_save_for_unconfigured_anthropic', () => {
    component.provider.set('anthropic');
    component.selectedTarget.set('anthropic');
    component.model.set('');
    component.oauthAuthenticated.set(false);
    component.apiKeyConfigured.set(false);
    fixture.detectChanges();
    const btn = fixture.nativeElement.querySelector('[data-testid="settings-llm-save"]');
    expect(btn.disabled).toBe(true);
  });

  it('enables_save_for_anthropic_with_api_key', () => {
    component.provider.set('anthropic');
    component.selectedTarget.set('anthropic');
    component.apiKeyConfigured.set(true);
    fixture.detectChanges();
    const btn = fixture.nativeElement.querySelector('[data-testid="settings-llm-save"]');
    expect(btn.disabled).toBe(false);
  });

  it('canSave is true for anthropic with a saved-unverified sign-in once dirty', () => {
    component.provider.set('anthropic');
    component.selectedTarget.set('anthropic');
    component.model.set('');
    component.oauthSignIn.set('saved_unverified');
    fixture.detectChanges();
    const btn = fixture.nativeElement.querySelector('[data-testid="settings-llm-save"]');
    expect(btn.disabled).toBe(false);
  });

  it('canSave stays false for anthropic when oauth_sign_in is none', () => {
    component.provider.set('anthropic');
    component.selectedTarget.set('anthropic');
    component.model.set('');
    component.oauthAuthenticated.set(false);
    component.apiKeyConfigured.set(false);
    component.oauthSignIn.set('none');
    fixture.detectChanges();
    const btn = fixture.nativeElement.querySelector('[data-testid="settings-llm-save"]');
    expect(btn.disabled).toBe(true);
  });

  it('renders_local_fields_in_order_url_key_discover', () => {
    component.provider.set('local');
    component.selectedTarget.set('local');
    fixture.detectChanges();
    const html = fixture.nativeElement.innerHTML as string;
    const url = html.indexOf('settings-llm-base-url');
    const key = html.indexOf('settings-llm-api-key');
    const disc = html.indexOf('settings-llm-refresh');
    expect(url).toBeGreaterThan(-1);
    expect(url).toBeLessThan(key);
    expect(key).toBeLessThan(disc);
  });

  it('shows base URL field for ollama provider; model field hidden until discovery', async () => {
    component.provider.set('ollama');
    component.selectedTarget.set('local');
    component.model.set('');
    fixture.changeDetectorRef.markForCheck();
    fixture.detectChanges();

    const baseUrlInput = fixture.nativeElement.querySelector(
      '[data-testid="settings-llm-base-url"]'
    );
    expect(baseUrlInput).not.toBeNull();
    const modelInput = fixture.nativeElement.querySelector('[data-testid="settings-llm-model"]');
    expect(modelInput).toBeNull();
  });

  it('shows model and base URL fields for lmstudio provider', async () => {
    component.provider.set('lmstudio');
    component.selectedTarget.set('local');
    fixture.changeDetectorRef.markForCheck();
    fixture.detectChanges();

    const baseUrlInput = fixture.nativeElement.querySelector(
      '[data-testid="settings-llm-base-url"]'
    );
    expect(baseUrlInput).not.toBeNull();
  });

  it('shows model and base URL fields for llamacpp provider', async () => {
    component.provider.set('llamacpp');
    component.selectedTarget.set('local');
    fixture.changeDetectorRef.markForCheck();
    fixture.detectChanges();

    const baseUrlInput = fixture.nativeElement.querySelector(
      '[data-testid="settings-llm-base-url"]'
    );
    expect(baseUrlInput).not.toBeNull();
  });

  it('uses default_base_url from backend as placeholder', async () => {
    component.provider.set('ollama');
    component.selectedTarget.set('local');
    component.defaultBaseUrl.set('http://host.docker.internal:11434');
    fixture.changeDetectorRef.markForCheck();
    fixture.detectChanges();

    const baseUrlInput = fixture.nativeElement.querySelector(
      '[data-testid="settings-llm-base-url"]'
    );
    expect(baseUrlInput).not.toBeNull();
    expect(baseUrlInput.placeholder).toBe('http://host.docker.internal:11434');
  });

  it('does not send api key env var field', async () => {
    let invokedArgs: Record<string, unknown> = {};
    mockTauri.invokeHandler = async (cmd: string, args?: Record<string, unknown>) => {
      if (cmd === 'update_llm_config') {
        invokedArgs = args ?? {};
        return undefined;
      }
      return undefined;
    };

    component.provider.set('ollama');
    await component.saveConfig();

    expect(Object.keys(invokedArgs)).not.toContain('apiKeyEnv');
  });

  it('renders save button', () => {
    fixture.detectChanges();
    const btn = fixture.nativeElement.querySelector('[data-testid="settings-llm-save"]');
    expect(btn).not.toBeNull();
    expect(btn.textContent.trim().toLowerCase()).toContain('save');
  });

  function setupDiscoveryMock(
    mockTauri: MockTauriService,
    opts: {
      provider?: string;
      baseUrl?: string;
      defaultBaseUrl?: string;
      model?: string;
      discover?: (args?: Record<string, unknown>) => Promise<string[]>;
    } = {}
  ): { discoverCalls: Array<Record<string, unknown> | undefined> } {
    const discoverCalls: Array<Record<string, unknown> | undefined> = [];
    mockTauri.invokeHandler = async (cmd: string, args?: Record<string, unknown>) => {
      switch (cmd) {
        case 'get_llm_config':
          return {
            provider: opts.provider ?? 'ollama',
            model: opts.model ?? null,
            base_url: opts.baseUrl ?? null,
            default_base_url: opts.defaultBaseUrl ?? 'http://host.docker.internal:11434',
          };
        case 'get_default_base_url': {
          const p = (args?.['provider'] as string) ?? '';
          const defaults: Record<string, string> = {
            ollama: opts.defaultBaseUrl ?? 'http://host.docker.internal:11434',
            lmstudio: 'http://host.docker.internal:1234',
            llamacpp: 'http://host.docker.internal:8080',
          };
          return defaults[p] ?? null;
        }
        case 'list_anthropic_models':
          return [];
        case 'update_llm_config':
          return undefined;
        case 'discover_llm_models':
          discoverCalls.push(args);
          if (opts.discover) {
            const ids = await opts.discover(args);
            return { models: ids.map((id) => ({ id })) };
          }
          return { models: [] };
        default:
          return undefined;
      }
    };
    return { discoverCalls };
  }

  it('renders a hint instead of a model select once discovery is ready', async () => {
    setupDiscoveryMock(mockTauri, {
      provider: 'ollama',
      discover: async () => ['llama3.3', 'qwen2.5'],
    });
    component.ngOnInit();
    await flushMicrotasks();
    component.baseUrl.set('http://host.docker.internal:11434');
    await component.discoverModels(true);
    fixture.detectChanges();

    expect(fixture.nativeElement.querySelector('[data-testid="settings-llm-model"]')).toBeNull();
    expect(
      fixture.nativeElement.querySelector('[data-testid="settings-llm-test-success"]')
    ).not.toBeNull();
  });

  it('editing_base_url_resets_discovery_state', async () => {
    setupDiscoveryMock(mockTauri, { provider: 'ollama', discover: async () => ['m1', 'm2'] });
    component.ngOnInit();
    await flushMicrotasks();
    component.baseUrl.set('http://host.docker.internal:11434');
    await component.discoverModels(true);
    expect(component.discoveryState().kind).toBe('ready');
    fixture.detectChanges();

    const input = fixture.nativeElement.querySelector(
      '[data-testid="settings-llm-base-url"]'
    ) as HTMLInputElement;
    input.value = 'http://host.docker.internal:1234';
    input.dispatchEvent(new Event('input'));
    fixture.detectChanges();

    expect(component.baseUrl()).toBe('http://host.docker.internal:1234');
    expect(component.discoveryState().kind).toBe('idle');
    const saveBtn = fixture.nativeElement.querySelector('[data-testid="settings-llm-save"]');
    expect(saveBtn.disabled).toBe(false);
  });

  it('discovery no longer auto-selects into the model signal (Task 18)', async () => {
    setupDiscoveryMock(mockTauri, {
      provider: 'ollama',
      discover: async () => ['llama3.3', 'qwen2.5'],
    });
    component.ngOnInit();
    await flushMicrotasks();
    component.baseUrl.set('http://host.docker.internal:11434');
    await component.discoverModels(true);
    fixture.detectChanges();

    expect(component.discoveryState().kind).toBe('ready');
    expect(component.model()).toBe('');
  });

  it('keeps_input_on_offline_failure', async () => {
    const errorSpy = vi.fn();
    component.errorOccurred.subscribe(errorSpy);
    setupDiscoveryMock(mockTauri, {
      provider: 'ollama',
      discover: async () => {
        throw new Error('offline');
      },
    });
    component.ngOnInit();
    await flushMicrotasks();
    component.baseUrl.set('http://host.docker.internal:11434');
    component.model.set('');
    await component.discoverModels(true);
    fixture.detectChanges();

    const el = fixture.nativeElement.querySelector('[data-testid="settings-llm-model"]');
    expect(el).toBeNull();
    expect(component.discoveryState().kind).toBe('failed');
    expect(errorSpy).not.toHaveBeenCalled();
  });

  it('skips_discovery_for_anthropic', async () => {
    const { discoverCalls } = setupDiscoveryMock(mockTauri, { provider: 'anthropic' });
    await component.ngOnInit();
    await fixture.whenStable();
    expect(discoverCalls.length).toBe(0);
  });

  it('does_not_probe_on_load_or_switch', async () => {
    const { discoverCalls } = setupDiscoveryMock(mockTauri, {
      provider: 'ollama',
      defaultBaseUrl: 'http://host.docker.internal:11434',
      discover: async () => ['m1'],
    });
    await component.ngOnInit();
    await fixture.whenStable();
    expect(discoverCalls.length).toBe(0);
    component.baseUrl.set('http://host.docker.internal:11434');
    await component.discoverModels(true);
    expect(discoverCalls.length).toBe(1);
  });

  it('refresh_button_invokes_discovery_bypassing_dedupe', async () => {
    const { discoverCalls } = setupDiscoveryMock(mockTauri, {
      provider: 'ollama',
      discover: async () => ['m'],
    });
    await component.ngOnInit();
    await fixture.whenStable();
    const before = discoverCalls.length;
    await component.discoverModels(true);
    await component.discoverModels(true);
    expect(discoverCalls.length).toBe(before + 2);
  });

  it('discovery does not overwrite a restored model absent from the list (a3)', async () => {
    setupDiscoveryMock(mockTauri, {
      provider: 'ollama',
      discover: async () => ['m1', 'm2'],
    });
    await component.ngOnInit();
    await fixture.whenStable();
    component.model.set('restored-not-on-server');
    await component.discoverModels(true);
    expect(component.model()).toBe('restored-not-on-server');
  });

  it('dedupes_provider_change_and_blur_on_same_url', async () => {
    const hanging = createDeferred<string[]>();
    const { discoverCalls } = setupDiscoveryMock(mockTauri, {
      provider: 'ollama',
      discover: async () => await hanging.promise,
    });
    component.provider.set('ollama');
    component.baseUrl.set('http://localhost:11434');
    const firstCall = component.discoverModels(false);
    await component.discoverModels(false);
    expect(discoverCalls.length).toBe(1);
    hanging.resolve(['m']);
    await firstCall;
  });

  it('discards_stale_response_on_rapid_blur', async () => {
    const slow = createDeferred<string[]>();
    let callIdx = 0;
    mockTauri.invokeHandler = async (cmd: string) => {
      if (cmd === 'discover_llm_models') {
        callIdx += 1;
        if (callIdx === 1) return await slow.promise;
        return { models: [{ id: 'model-from-second' }] };
      }
      return undefined;
    };
    component.provider.set('ollama');
    component.baseUrl.set('http://a.invalid');
    const firstCall = component.discoverModels(false);
    await Promise.resolve();
    component.baseUrl.set('http://b.invalid');
    await component.discoverModels(false);
    slow.resolve(['model-from-first']);
    await firstCall;
    await fixture.whenStable();
    const st = component.discoveryState();
    expect(st.kind).toBe('ready');
    if (st.kind === 'ready') {
      expect(st.models).toEqual([{ id: 'model-from-second' }]);
      expect(st.url).toBe('http://b.invalid');
    }
  });

  it('onProviderChange_clears_stale_models', async () => {
    setupDiscoveryMock(mockTauri, {
      provider: 'ollama',
      discover: async () => ['m'],
    });
    component.ngOnInit();
    await flushMicrotasks();
    component.baseUrl.set('http://host.docker.internal:11434');
    await component.discoverModels(true);
    expect(component.discoveryState().kind).toBe('ready');
    component.provider.set('lmstudio');
    await component.onProviderChange();
    expect(component.discoveryState().kind).toBe('idle');
  });

  it('preserves_legacy_model_spoza_listy', async () => {
    setupDiscoveryMock(mockTauri, {
      provider: 'ollama',
      model: 'legacy',
      baseUrl: 'http://localhost:11434',
      discover: async () => ['a', 'b'],
    });
    await component.ngOnInit();
    await fixture.whenStable();
    fixture.detectChanges();

    expect(component.model()).toBe('legacy');
    expect(component.discoveryState().kind).toBe('idle');
    expect(fixture.nativeElement.querySelector('[data-testid="settings-llm-model"]')).toBeNull();
  });

  it('shows_saved_model_without_discovery', async () => {
    mockTauri.invokeHandler = async (cmd: string) => {
      if (cmd === 'get_llm_config') {
        return {
          provider: 'local',
          model: 'gemma',
          base_url: 'http://host.docker.internal:8888',
          providers: [
            {
              id: 'local',
              kind: 'local',
              base_url: 'http://host.docker.internal:8888',
              model: 'gemma',
              has_api_key: false,
              has_custom_headers: false,
            },
          ],
          active: { provider_id: 'local', model: 'gemma' },
        };
      }
      if (cmd === 'list_anthropic_models') return [];
      return undefined;
    };
    await component.ngOnInit();
    await fixture.whenStable();
    fixture.detectChanges();
    expect(component.model()).toBe('gemma');
    expect(fixture.nativeElement.querySelector('[data-testid="settings-llm-model"]')).toBeNull();
  });

  it('hides_model_field_on_discovery_failure', async () => {
    setupDiscoveryMock(mockTauri, {
      provider: 'local',
      discover: async () => {
        throw new Error('auth');
      },
    });
    component.provider.set('local');
    component.selectedTarget.set('local');
    component.model.set('');
    component.baseUrl.set('http://host.docker.internal:8888');
    await component.discoverModels(true);
    fixture.changeDetectorRef.markForCheck();
    fixture.detectChanges();
    expect(component.discoveryState().kind).toBe('failed');
    expect(fixture.nativeElement.querySelector('[data-testid="settings-llm-model"]')).toBeNull();
    const err = fixture.nativeElement.querySelector('[data-testid="settings-llm-discovery-error"]');
    expect(err.textContent).toContain('API key');
  });

  it('explicit_discovery_renders_a_hint_and_keeps_the_listed_model_signal', async () => {
    setupDiscoveryMock(mockTauri, {
      provider: 'ollama',
      model: 'legacy',
      baseUrl: null as unknown as string,
      defaultBaseUrl: 'http://host.docker.internal:11434',
      discover: async () => ['legacy', 'a', 'b'],
    });
    component.ngOnInit();
    await flushMicrotasks();
    await component.discoverModels(true);
    fixture.detectChanges();

    expect(component.model()).toBe('legacy');
    expect(component.discoveryState().kind).toBe('ready');
    expect(fixture.nativeElement.querySelector('[data-testid="settings-llm-model"]')).toBeNull();
    expect(
      fixture.nativeElement.querySelector('[data-testid="settings-llm-test-success"]')
    ).not.toBeNull();
  });

  it('non_default_stored_base_url_stays_idle_on_init', async () => {
    const { discoverCalls } = setupDiscoveryMock(mockTauri, {
      provider: 'ollama',
      baseUrl: 'http://169.254.169.254',
      discover: async () => {
        throw new Error('URL host 169.254.169.254: private/reserved');
      },
    });
    await component.ngOnInit();
    await fixture.whenStable();
    fixture.detectChanges();

    expect(discoverCalls.length).toBe(0);
    expect(component.discoveryState().kind).toBe('idle');
    const el = fixture.nativeElement.querySelector('[data-testid="settings-llm-model"]');
    expect(el).toBeNull();
  });

  it('non_default_stored_base_url_probes_on_explicit_refresh', async () => {
    const { discoverCalls } = setupDiscoveryMock(mockTauri, {
      provider: 'ollama',
      baseUrl: 'http://169.254.169.254',
      discover: async () => {
        throw new Error('URL host 169.254.169.254: private/reserved');
      },
    });
    await component.ngOnInit();
    await fixture.whenStable();
    expect(discoverCalls.length).toBe(0);

    await component.discoverModels(true);
    expect(discoverCalls.length).toBe(1);
    expect(component.discoveryState().kind).toBe('failed');
  });

  it('skips_auto_probe_for_persisted_non_default_url', async () => {
    const { discoverCalls } = setupDiscoveryMock(mockTauri, {
      provider: 'ollama',
      baseUrl: 'http://192.168.1.50:11434',
      defaultBaseUrl: 'http://host.docker.internal:11434',
      discover: async () => ['malicious-model'],
    });

    await component.ngOnInit();
    await fixture.whenStable();

    expect(discoverCalls.length).toBe(0);
    expect(component.discoveryState().kind).toBe('idle');
  });

  it('onProviderChange_increments_counter_before_state_reset', async () => {
    setupDiscoveryMock(mockTauri, { provider: 'ollama' });
    (component as unknown as Record<string, number>)['discoveryCounter'] = 5;
    component.provider.set('ollama');
    component.discoveryState.set({
      kind: 'in-flight',
      url: 'http://prev',
      id: 5,
    });
    component.provider.set('lmstudio');
    await component.onProviderChange();

    const currentCounter = (component as unknown as Record<string, number>)['discoveryCounter'];
    expect(currentCounter).toBeGreaterThan(5);

    const stInflight = component.discoveryState();
    if (stInflight.kind === 'in-flight') {
      expect(stInflight.id).toBeGreaterThan(5);
    }
  });

  it('maps_unsupported_error_to_unsupported_reason', async () => {
    setupDiscoveryMock(mockTauri, {
      provider: 'ollama',
      discover: async () => {
        throw new Error('unsupported');
      },
    });
    component.provider.set('ollama');
    component.baseUrl.set('http://localhost:11434');
    await component.discoverModels(false);

    expect(component.discoveryState().kind).toBe('failed');
    const fs = component.discoveryState();
    if (fs.kind === 'failed') {
      expect(fs.reason).toBe('unsupported');
    }
    const unsupportedMsg = component.discoveryFailureMessage();
    expect(unsupportedMsg.length).toBeGreaterThan(0);
    const offlineMsg = (() => {
      const saved = component.discoveryState();
      component.discoveryState.set({
        kind: 'failed',
        url: 'http://localhost:11434',
        reason: 'offline',
      });
      const m = component.discoveryFailureMessage();
      component.discoveryState.set(saved);
      return m;
    })();
    expect(unsupportedMsg).not.toBe(offlineMsg);
  });

  it('maps_empty_error_to_other_reason', async () => {
    setupDiscoveryMock(mockTauri, {
      provider: 'ollama',
      discover: async () => {
        throw new Error('empty');
      },
    });
    component.provider.set('ollama');
    component.baseUrl.set('http://localhost:11434');
    await component.discoverModels(false);

    expect(component.discoveryState().kind).toBe('failed');
    const fs = component.discoveryState();
    if (fs.kind === 'failed') {
      expect(fs.reason).toBe('other');
    }
    const otherMsg = component.discoveryFailureMessage();
    expect(otherMsg.length).toBeGreaterThan(0);
    const offlineMsg = (() => {
      const saved = component.discoveryState();
      component.discoveryState.set({
        kind: 'failed',
        url: 'http://localhost:11434',
        reason: 'offline',
      });
      const m = component.discoveryFailureMessage();
      component.discoveryState.set(saved);
      return m;
    })();
    expect(otherMsg).not.toBe(offlineMsg);
  });

  const offlineMessageFor = (url: string): string => {
    const saved = component.discoveryState();
    component.discoveryState.set({ kind: 'failed', url, reason: 'offline' });
    const m = component.discoveryFailureMessage();
    component.discoveryState.set(saved);
    return m;
  };

  it('maps_auth_error_to_auth_reason', async () => {
    setupDiscoveryMock(mockTauri, {
      provider: 'local',
      discover: async () => {
        throw new Error('auth');
      },
    });
    component.provider.set('local');
    component.baseUrl.set('http://host.docker.internal:8888');
    await component.discoverModels(false);

    expect(component.discoveryState().kind).toBe('failed');
    const fs = component.discoveryState();
    if (fs.kind === 'failed') {
      expect(fs.reason).toBe('auth');
    }
    const msg = component.discoveryFailureMessage();
    expect(msg).toContain('API key');
    expect(msg).not.toBe(offlineMessageFor('http://host.docker.internal:8888'));
  });

  it('maps_http_status_error_to_server_error_reason', async () => {
    setupDiscoveryMock(mockTauri, {
      provider: 'local',
      discover: async () => {
        throw new Error('LLM server returned HTTP 500');
      },
    });
    component.provider.set('local');
    component.baseUrl.set('http://host.docker.internal:8888');
    await component.discoverModels(false);

    expect(component.discoveryState().kind).toBe('failed');
    const fs = component.discoveryState();
    if (fs.kind === 'failed') {
      expect(fs.reason).toBe('server-error');
      expect(fs.status).toBe(500);
    }
    const msg = component.discoveryFailureMessage();
    expect(msg).toContain('500');
    expect(msg).not.toBe(offlineMessageFor('http://host.docker.internal:8888'));
  });

  it('maps_html_response_to_server_error_without_status', async () => {
    setupDiscoveryMock(mockTauri, {
      provider: 'local',
      discover: async () => {
        throw new Error('LLM server returned an HTML response');
      },
    });
    component.provider.set('local');
    component.baseUrl.set('http://host.docker.internal:8888');
    await component.discoverModels(false);

    expect(component.discoveryState().kind).toBe('failed');
    const fs = component.discoveryState();
    if (fs.kind === 'failed') {
      expect(fs.reason).toBe('server-error');
      expect(fs.status).toBeUndefined();
    }
    expect(component.discoveryFailureMessage().length).toBeGreaterThan(0);
  });

  it('keeps_connect_failure_as_offline', async () => {
    setupDiscoveryMock(mockTauri, {
      provider: 'local',
      discover: async () => {
        throw new Error('LLM model discovery: request failed: error sending request');
      },
    });
    component.provider.set('local');
    component.baseUrl.set('http://host.docker.internal:8888');
    await component.discoverModels(false);

    expect(component.discoveryState().kind).toBe('failed');
    const fs = component.discoveryState();
    if (fs.kind === 'failed') {
      expect(fs.reason).toBe('offline');
    }
    expect(component.discoveryFailureMessage()).toContain('not reachable');
  });

  it('save_falls_back_to_default_base_url_for_local_provider_with_blank_url', async () => {
    let invokedArgs: Record<string, unknown> = {};
    mockTauri.invokeHandler = async (cmd: string, args?: Record<string, unknown>) => {
      if (cmd === 'update_llm_config') {
        invokedArgs = args ?? {};
        return undefined;
      }
      if (cmd === 'discover_llm_models') {
        return { models: [{ id: 'llama3.3' }] };
      }
      return undefined;
    };

    component.provider.set('ollama');
    component.baseUrl.set('');
    component.defaultBaseUrl.set('http://host.docker.internal:11434');
    component.model.set('llama3.3');

    await component.saveConfig();

    const update = invokedArgs['update'] as Record<string, unknown>;
    expect(update['base_url']).toBe('http://host.docker.internal:11434');
    expect(update['base_url']).not.toBeNull();
    expect(update['base_url']).not.toBe('');
  });

  it('save_rejects_local_provider_with_no_model_and_no_base_url', async () => {
    let invokeCalled = false;
    mockTauri.invokeHandler = async (cmd: string) => {
      if (cmd === 'update_llm_config') {
        invokeCalled = true;
      }
      return undefined;
    };

    let emittedError = '';
    component.errorOccurred.subscribe((msg: string) => {
      emittedError = msg;
    });

    component.provider.set('ollama');
    component.baseUrl.set('');
    component.model.set('');

    await component.saveConfig();

    expect(invokeCalled).toBe(false);
    expect(emittedError).toContain('model name is required');
  });

  it('canSave and saveConfig agree a whitespace-only local model is no model (Defect 19)', async () => {
    let invokeCalled = false;
    mockTauri.invokeHandler = async (cmd: string) => {
      if (cmd === 'update_llm_config') {
        invokeCalled = true;
      }
      return undefined;
    };

    let emittedError = '';
    component.errorOccurred.subscribe((msg: string) => {
      emittedError = msg;
    });

    component.provider.set('ollama');
    component.baseUrl.set('');
    component.defaultBaseUrl.set('');
    component.model.set('   ');

    expect(component['canSave']()).toBe(false);

    await component.saveConfig();

    expect(invokeCalled).toBe(false);
    expect(emittedError).toContain('model name is required');
  });

  it('save_allows_anthropic_with_empty_model', async () => {
    let invokeCalled = false;
    mockTauri.invokeHandler = async (cmd: string) => {
      if (cmd === 'update_llm_config') {
        invokeCalled = true;
      }
      return undefined;
    };

    component.provider.set('anthropic');
    component.baseUrl.set('');
    component.model.set('');

    await component.saveConfig();

    expect(invokeCalled).toBe(true);
  });

  it('renders the openrouter permanent remote row with no add or remove controls', () => {
    expect(component.extraProviders().map((p) => p.id)).toEqual(['openrouter']);
    fixture.detectChanges();

    const el: HTMLElement = fixture.nativeElement;
    expect(el.querySelector('[data-testid="settings-llm-extra-openrouter"]')).toBeTruthy();
    expect(el.querySelector('[data-testid="settings-llm-add-openrouter"]')).toBeNull();
    expect(el.querySelector('[data-testid="settings-llm-extra-remove-openrouter"]')).toBeNull();
  });

  it('does not persist unconfigured permanent rows', async () => {
    let captured: Record<string, unknown> | null = null;
    mockTauri.invokeHandler = async (cmd: string, args?: Record<string, unknown>) => {
      if (cmd === 'update_llm_config') captured = args?.['update'] as Record<string, unknown>;
      if (cmd === 'get_auth_status')
        return { api_key_configured: false, provider_configured: true };
      return undefined;
    };

    component.provider.set('anthropic');
    component.selectedTarget.set('anthropic');
    await component.saveConfig();

    const ids = (captured!['providers'] as Array<Record<string, unknown>>).map((p) => p['id']);
    expect(ids).not.toContain('openrouter');
  });

  it('toggles a row open and closed without changing the active provider', () => {
    const entry = component.extraProviders()[0];
    const activeBefore = component.selectedTarget();

    component.toggleExtraExpanded(entry);
    expect(component.expandedExtraId).toBe(entry.id);
    component.toggleExtraExpanded(entry);
    expect(component.expandedExtraId).toBeNull();
    expect(component.selectedTarget()).toBe(activeBefore);
  });

  it('whole-bar click activates a row; second click toggles its panel', () => {
    const entry = component.extraProviders()[0];

    component.onExtraHeaderClick(entry);
    expect(component.selectedTarget()).toBe('openrouter');
    expect(component.expandedExtraId).toBe('openrouter');

    component.onExtraHeaderClick(entry);
    expect(component.selectedTarget()).toBe('openrouter');
    expect(component.expandedExtraId).toBeNull();

    component.onExtraHeaderClick(entry);
    expect(component.expandedExtraId).toBe('openrouter');
  });

  describe('OpenRouter picked before the initial loads land (SPEED-861)', () => {
    const SELECT = '[data-testid="settings-llm-extra-select-openrouter"]';
    const KEY = '[data-testid="settings-llm-extra-key-openrouter"]';
    const REFRESH = '[data-testid="settings-llm-extra-refresh-openrouter"]';
    const SAVE = '[data-testid="settings-llm-save"]';

    let pendingConfig: Deferred<unknown>;
    let pendingAuthStatus: Deferred<AuthStatusResponse>;

    const anthropicConfig = {
      provider: 'anthropic',
      model: null,
      base_url: null,
      default_base_url: null,
      providers: [{ id: 'anthropic', kind: 'anthropic_oauth', has_api_key: false }],
      active: { provider_id: 'anthropic', model: null },
    };

    beforeEach(() => {
      pendingConfig = createDeferred<unknown>();
      pendingAuthStatus = createDeferred<AuthStatusResponse>();
      mockTauri.invokeHandler = async (cmd: string) => {
        switch (cmd) {
          case 'get_llm_config':
            return pendingConfig.promise;
          case 'get_auth_status':
            return pendingAuthStatus.promise;
          case 'discover_llm_models':
            return { models: [{ id: 'deepseek/deepseek-v4-flash' }] };
          case 'get_default_base_url':
            return 'http://host.docker.internal:11434';
          default:
            return undefined;
        }
      };
    });

    function el<T extends HTMLElement>(selector: string): T {
      return fixture.nativeElement.querySelector(selector) as T;
    }

    function pickOpenRouterAndTypeKey(key: string): void {
      el<HTMLButtonElement>(SELECT).click();
      fixture.detectChanges();
      const input = el<HTMLInputElement>(KEY);
      input.value = key;
      input.dispatchEvent(new Event('input'));
      fixture.detectChanges();
    }

    async function testConnection(): Promise<void> {
      el<HTMLButtonElement>(REFRESH).click();
      await flushMicrotasks();
      fixture.detectChanges();
    }

    it('keeps the pick, the typed key and an enabled Save when the config lands afterwards', async () => {
      fixture.detectChanges();
      pickOpenRouterAndTypeKey('sk-or-v1-early');

      pendingConfig.resolve(anthropicConfig);
      await flushMicrotasks();
      fixture.detectChanges();
      await testConnection();

      expect(component.selectedTarget()).toBe('openrouter');
      expect(component.expandedExtraId).toBe('openrouter');
      expect(el<HTMLInputElement>(KEY).value).toBe('sk-or-v1-early');
      expect(el<HTMLButtonElement>(SAVE).disabled).toBe(false);
    });

    it('enables Save after a connection test when the auth status lands after the pick', async () => {
      fixture.componentRef.setInput('activeProject', 'proj');
      fixture.detectChanges();
      pendingConfig.resolve(anthropicConfig);
      await flushMicrotasks();
      fixture.detectChanges();

      pickOpenRouterAndTypeKey('sk-or-v1-early');
      pendingAuthStatus.resolve({
        api_key_configured: false,
        oauth_authenticated: false,
        needs_anthropic_auth: true,
        provider_configured: false,
      });
      await flushMicrotasks();
      fixture.detectChanges();
      await testConnection();

      expect(component.selectedTarget()).toBe('openrouter');
      expect(el<HTMLButtonElement>(SAVE).disabled).toBe(false);
    });

    it('merges the saved OpenRouter entry into the row the user is already editing', async () => {
      fixture.detectChanges();
      pickOpenRouterAndTypeKey('sk-or-v1-replacement');

      pendingConfig.resolve({
        ...anthropicConfig,
        providers: [
          { id: 'anthropic', kind: 'anthropic_oauth', has_api_key: false },
          {
            id: 'openrouter',
            kind: 'open_router',
            has_api_key: true,
            model: 'deepseek/deepseek-v4-flash',
            context_tokens: 163840,
          },
        ],
        active: { provider_id: 'openrouter', model: 'deepseek/deepseek-v4-flash' },
      });
      await flushMicrotasks();
      fixture.detectChanges();

      const row = component.extraProviders().find((r) => r.id === 'openrouter')!;
      expect(row.keyInput).toBe('sk-or-v1-replacement');
      expect(row.hasKey).toBe(true);
      expect(row.model).toBe('deepseek/deepseek-v4-flash');
      expect(row.contextTokens).toBe(163840);
      expect(row.lastTest).toEqual({ fp: 'v:sk-or-v1-replacement', passed: true });
      expect(el<HTMLButtonElement>(SAVE).disabled).toBe(false);
    });

    it('keeps the local card picked before the config lands and lets it be saved', async () => {
      fixture.detectChanges();
      el<HTMLButtonElement>('[data-testid="settings-llm-provider-local"]').click();
      await flushMicrotasks();

      pendingConfig.resolve(anthropicConfig);
      await flushMicrotasks();
      fixture.detectChanges();

      expect(component.selectedTarget()).toBe('local');
      expect(component.provider()).toBe('local');
      expect(component.baseUrl()).toBe('http://host.docker.internal:11434');
      expect(el<HTMLButtonElement>(SAVE).disabled).toBe(false);
    });

    it('keeps the anthropic card picked before a config with an active OpenRouter lands', async () => {
      fixture.detectChanges();
      el<HTMLButtonElement>('[data-testid="settings-llm-provider-anthropic"]').click();
      await flushMicrotasks();

      pendingConfig.resolve({
        ...anthropicConfig,
        providers: [
          { id: 'anthropic', kind: 'anthropic_oauth', has_api_key: false },
          { id: 'openrouter', kind: 'open_router', has_api_key: true, model: 'deepseek/x' },
        ],
        active: { provider_id: 'openrouter', model: 'deepseek/x' },
      });
      await flushMicrotasks();
      fixture.detectChanges();

      expect(component.selectedTarget()).toBe('anthropic');
      expect(component.provider()).toBe('anthropic');
    });

    it('applies only the last pick made while the config loads', async () => {
      fixture.detectChanges();
      el<HTMLButtonElement>(SELECT).click();
      el<HTMLButtonElement>('[data-testid="settings-llm-provider-local"]').click();
      await flushMicrotasks();

      pendingConfig.resolve(anthropicConfig);
      await flushMicrotasks();
      fixture.detectChanges();

      expect(component.selectedTarget()).toBe('local');
      expect(component.provider()).toBe('local');
    });
  });

  it('preserves the inactive local entry verbatim across a save', async () => {
    let captured: Record<string, unknown> | null = null;
    mockTauri.invokeHandler = async (cmd: string, args?: Record<string, unknown>) => {
      if (cmd === 'get_llm_config') {
        return {
          provider: 'anthropic',
          model: null,
          base_url: null,
          default_base_url: null,
          providers: [
            { id: 'anthropic', kind: 'anthropic_oauth', has_api_key: false },
            {
              id: 'local',
              kind: 'local',
              base_url: 'http://host.docker.internal:9000',
              model: 'unsloth/Qwen3.6-35B-A3B',
              has_api_key: true,
              context_tokens: 262144,
            },
            { id: 'openrouter', kind: 'open_router', has_api_key: true },
          ],
          active: { provider_id: 'openrouter', model: 'deepseek/deepseek-v4-flash' },
        };
      }
      if (cmd === 'update_llm_config') captured = args?.['update'] as Record<string, unknown>;
      if (cmd === 'get_auth_status')
        return { api_key_configured: false, provider_configured: true };
      if (cmd === 'discover_llm_models') {
        return { models: [{ id: 'deepseek/deepseek-v4-flash' }] };
      }
      return undefined;
    };

    component.ngOnInit();
    await fixture.whenStable();
    await component.saveConfig();

    const providers = captured!['providers'] as Array<Record<string, unknown>>;
    const local = providers.find((p) => p['id'] === 'local')!;
    expect(local['base_url']).toBe('http://host.docker.internal:9000');
    expect(local['model']).toBe('unsloth/Qwen3.6-35B-A3B');
    expect(local['has_api_key']).toBe(true);
    expect(local['context_tokens']).toBe(262144);
    const or = providers.find((p) => p['id'] === 'openrouter')!;
    expect(or['model']).toBe('deepseek/deepseek-v4-flash');
  });

  it('restores the local model and url when switching back to the local card', async () => {
    mockTauri.invokeHandler = async (cmd: string) => {
      if (cmd === 'get_llm_config') {
        return {
          provider: 'anthropic',
          model: null,
          base_url: null,
          default_base_url: null,
          providers: [
            { id: 'anthropic', kind: 'anthropic_oauth', has_api_key: false },
            {
              id: 'local',
              kind: 'local',
              base_url: 'http://host.docker.internal:9000',
              model: 'unsloth/Qwen3.6-35B-A3B',
            },
          ],
          active: { provider_id: 'anthropic', model: null },
        };
      }
      if (cmd === 'discover_llm_models') throw new Error('offline');
      return undefined;
    };

    component.ngOnInit();
    await fixture.whenStable();
    await component.selectProvider('local');

    expect(component.baseUrl()).toBe('http://host.docker.internal:9000');
    expect(component.model()).toBe('unsloth/Qwen3.6-35B-A3B');
  });

  it('saves an api key on a non-active row without requiring a model', async () => {
    const keyCalls: Array<Record<string, unknown>> = [];
    let captured: Record<string, unknown> | null = null;
    mockTauri.invokeHandler = async (cmd: string, args?: Record<string, unknown>) => {
      if (cmd === 'update_llm_config') captured = args?.['update'] as Record<string, unknown>;
      if (cmd === 'set_llm_provider_key') keyCalls.push(args ?? {});
      if (cmd === 'get_auth_status')
        return { api_key_configured: false, provider_configured: true };
      return undefined;
    };

    component.provider.set('anthropic');
    component.selectedTarget.set('anthropic');
    component.toggleExtraExpanded(component.extraProviders()[0]);
    component.onExtraKeyInput(component.extraProviders()[0], 'sk-or-v1-fresh');

    await component.saveConfig();

    expect(keyCalls).toEqual([{ providerId: 'openrouter', key: 'sk-or-v1-fresh', project: null }]);
    const active = captured!['active'] as Record<string, unknown>;
    expect(active['provider_id']).toBe('anthropic');
  });

  it('names the project the form was loaded for in every save write', async () => {
    const keyCalls: Array<Record<string, unknown>> = [];
    let captured: Record<string, unknown> | null = null;
    mockTauri.invokeHandler = async (cmd: string, args?: Record<string, unknown>) => {
      if (cmd === 'update_llm_config') captured = args?.['update'] as Record<string, unknown>;
      if (cmd === 'set_llm_provider_key') keyCalls.push(args ?? {});
      if (cmd === 'get_auth_status')
        return { api_key_configured: false, provider_configured: true };
      return undefined;
    };
    fixture.componentRef.setInput('activeProject', 'alpha');

    component.provider.set('anthropic');
    component.selectedTarget.set('anthropic');
    component.toggleExtraExpanded(component.extraProviders()[0]);
    component.onExtraKeyInput(component.extraProviders()[0], 'sk-or-v1-fresh');
    await component.saveConfig();

    expect(keyCalls.map((c) => c['project'])).toEqual(['alpha']);
    expect(captured!['project']).toBe('alpha');
  });

  it('save sends the full v2 provider set and active selection', async () => {
    let captured: Record<string, unknown> | null = null;
    const keyCalls: Array<Record<string, unknown>> = [];
    mockTauri.invokeHandler = async (cmd: string, args?: Record<string, unknown>) => {
      if (cmd === 'update_llm_config') captured = args?.['update'] as Record<string, unknown>;
      if (cmd === 'set_llm_provider_key') keyCalls.push(args ?? {});
      if (cmd === 'get_auth_status')
        return { api_key_configured: false, provider_configured: true };
      if (cmd === 'discover_llm_models') {
        return { models: [{ id: 'qwen/qwen3-coder' }] };
      }
      return undefined;
    };

    component.toggleExtraExpanded(component.extraProviders()[0]);
    const extra = component.extraProviders()[0];
    extra.model = 'qwen/qwen3-coder';
    component.onExtraKeyInput(extra, 'sk-or-v1-test');
    component.selectExtraProvider(extra);

    await component.saveConfig();

    expect(captured).not.toBeNull();
    const update = captured!;
    const providers = update['providers'] as Array<Record<string, unknown>>;
    expect(providers.map((p) => p['id'])).toContain('anthropic');
    expect(providers.map((p) => p['id'])).toContain('openrouter');
    const or = providers.find((p) => p['id'] === 'openrouter')!;
    expect(or['kind']).toBe('open_router');
    expect(or['has_api_key']).toBe(true);
    const active = update['active'] as Record<string, unknown>;
    expect(active['provider_id']).toBe('openrouter');
    expect(active['model']).toBe('qwen/qwen3-coder');
    expect(JSON.stringify(update)).not.toContain('sk-or-v1-test');
    expect(keyCalls).toEqual([{ providerId: 'openrouter', key: 'sk-or-v1-test', project: null }]);
  });

  it('openrouter rows fetch the tool-capable catalog but render no model selector', async () => {
    const discoverArgs: Array<Record<string, unknown>> = [];
    mockTauri.invokeHandler = async (cmd: string, args?: Record<string, unknown>) => {
      if (cmd === 'discover_llm_models') {
        discoverArgs.push((args?.['args'] as Record<string, unknown>) ?? {});
        return {
          models: [
            { id: 'deepseek/deepseek-v3.2', context_tokens: 163840 },
            { id: 'qwen/qwen3-coder', context_tokens: 262144 },
          ],
        };
      }
      return undefined;
    };

    component.toggleExtraExpanded(component.extraProviders()[0]);
    component.extraProviders()[0].keyInput = 'sk-or-x';
    await component.discoverExtraModels(component.extraProviders()[0]);
    await flushMicrotasks();
    fixture.detectChanges();

    expect(discoverArgs).toEqual([{ provider: 'openrouter', baseUrl: '', apiKey: 'sk-or-x' }]);
    expect(component.extraProviders()[0].models).toEqual([
      { id: 'deepseek/deepseek-v3.2', context_tokens: 163840 },
      { id: 'qwen/qwen3-coder', context_tokens: 262144 },
    ]);
    expect(
      fixture.nativeElement.querySelector('[data-testid="settings-llm-extra-model-openrouter"]')
    ).toBeNull();
  });

  it('openrouter catalog failure hides the model field (no fallback)', async () => {
    mockTauri.invokeHandler = async (cmd: string) => {
      if (cmd === 'discover_llm_models') throw new Error('empty');
      return undefined;
    };

    component.toggleExtraExpanded(component.extraProviders()[0]);
    component.extraProviders()[0].keyInput = 'sk-or-x';
    await component.discoverExtraModels(component.extraProviders()[0]);
    await flushMicrotasks();
    fixture.detectChanges();

    expect(
      fixture.nativeElement.querySelector('[data-testid="settings-llm-extra-model-openrouter"]')
    ).toBeNull();
    expect(component.extraProviders()[0].models).toBeNull();
  });

  it('openrouter auth failure shows the inline key error (no silent dead end)', async () => {
    mockTauri.invokeHandler = async (cmd: string) => {
      if (cmd === 'discover_llm_models') throw new Error('auth');
      return undefined;
    };

    component.toggleExtraExpanded(component.extraProviders()[0]);
    component.onExtraKeyInput(component.extraProviders()[0], 'sk-or-bad');
    await component.discoverExtraModels(component.extraProviders()[0]);
    await flushMicrotasks();
    fixture.detectChanges();

    const err = fixture.nativeElement.querySelector(
      '[data-testid="settings-llm-extra-discovery-error-openrouter"]'
    );
    expect(err).not.toBeNull();
    expect(err.textContent).toContain('Authentication failed — check the API key.');
    expect(
      fixture.nativeElement.querySelector('[data-testid="settings-llm-extra-model-openrouter"]')
    ).toBeNull();
  });

  it('openrouter non-auth failure shows a generic inline discovery error', async () => {
    mockTauri.invokeHandler = async (cmd: string) => {
      if (cmd === 'discover_llm_models') throw new Error('connection refused');
      return undefined;
    };

    component.toggleExtraExpanded(component.extraProviders()[0]);
    component.onExtraKeyInput(component.extraProviders()[0], 'sk-or-x');
    await component.discoverExtraModels(component.extraProviders()[0]);
    await flushMicrotasks();
    fixture.detectChanges();

    const err = fixture.nativeElement.querySelector(
      '[data-testid="settings-llm-extra-discovery-error-openrouter"]'
    );
    expect(err).not.toBeNull();
    expect(err.textContent).toContain('Model discovery failed');
  });

  it('openrouter HTTP-status failure surfaces the status code inline', async () => {
    mockTauri.invokeHandler = async (cmd: string) => {
      if (cmd === 'discover_llm_models') throw new Error('LLM server returned HTTP 500');
      return undefined;
    };

    component.toggleExtraExpanded(component.extraProviders()[0]);
    component.onExtraKeyInput(component.extraProviders()[0], 'sk-or-x');
    await component.discoverExtraModels(component.extraProviders()[0]);
    await flushMicrotasks();
    fixture.detectChanges();

    const err = fixture.nativeElement.querySelector(
      '[data-testid="settings-llm-extra-discovery-error-openrouter"]'
    );
    expect(err.textContent).toContain('HTTP 500');
  });

  it('a successful re-discovery clears the openrouter inline error', async () => {
    let fail = true;
    mockTauri.invokeHandler = async (cmd: string) => {
      if (cmd === 'discover_llm_models') {
        if (fail) throw new Error('auth');
        return { models: [{ id: 'qwen/qwen3-coder', context_tokens: 262144 }] };
      }
      return undefined;
    };
    const errSelector = '[data-testid="settings-llm-extra-discovery-error-openrouter"]';

    component.toggleExtraExpanded(component.extraProviders()[0]);
    component.onExtraKeyInput(component.extraProviders()[0], 'sk-or-x');
    await component.discoverExtraModels(component.extraProviders()[0]);
    fixture.detectChanges();
    expect(fixture.nativeElement.querySelector(errSelector)).not.toBeNull();

    fail = false;
    await component.discoverExtraModels(component.extraProviders()[0]);
    fixture.detectChanges();

    expect(fixture.nativeElement.querySelector(errSelector)).toBeNull();
    expect(
      fixture.nativeElement.querySelector('[data-testid="settings-llm-extra-model-openrouter"]')
    ).toBeNull();
    expect(
      fixture.nativeElement.querySelector(
        '[data-testid="settings-llm-extra-test-success-openrouter"]'
      )
    ).not.toBeNull();
  });

  it('editing the openrouter key resets the inline discovery error', async () => {
    mockTauri.invokeHandler = async (cmd: string) => {
      if (cmd === 'discover_llm_models') throw new Error('auth');
      return undefined;
    };
    const errSelector = '[data-testid="settings-llm-extra-discovery-error-openrouter"]';

    component.toggleExtraExpanded(component.extraProviders()[0]);
    component.onExtraKeyInput(component.extraProviders()[0], 'sk-or-bad');
    await component.discoverExtraModels(component.extraProviders()[0]);
    fixture.detectChanges();
    expect(fixture.nativeElement.querySelector(errSelector)).not.toBeNull();

    component.onExtraKeyInput(component.extraProviders()[0], 'sk-or-new');
    fixture.detectChanges();

    expect(fixture.nativeElement.querySelector(errSelector)).toBeNull();
  });

  it('reloading config resets a stale openrouter discovery error (fresh rows)', async () => {
    component.extraProviders()[0].discoverError = { reason: 'auth' };

    component.ngOnInit();
    await fixture.whenStable();
    await flushMicrotasks();

    expect(component.extraProviders()[0].discoverError).toBeNull();
  });

  it('save persists the loaded context window for remote providers (no live pick)', async () => {
    let captured: Record<string, unknown> | null = null;
    mockTauri.invokeHandler = async (cmd: string, args?: Record<string, unknown>) => {
      if (cmd === 'get_llm_config') {
        return {
          provider: 'anthropic',
          model: null,
          base_url: null,
          default_base_url: null,
          providers: [
            { id: 'anthropic', kind: 'anthropic_oauth', has_api_key: false },
            {
              id: 'openrouter',
              kind: 'open_router',
              model: 'qwen/qwen3-coder',
              has_api_key: true,
              context_tokens: 262144,
            },
          ],
          active: { provider_id: 'openrouter', model: 'qwen/qwen3-coder' },
        };
      }
      if (cmd === 'update_llm_config') captured = args?.['update'] as Record<string, unknown>;
      if (cmd === 'get_auth_status')
        return { api_key_configured: false, provider_configured: true };
      if (cmd === 'discover_llm_models') {
        return { models: [{ id: 'qwen/qwen3-coder' }] };
      }
      return undefined;
    };

    component.ngOnInit();
    await fixture.whenStable();
    await component.saveConfig();

    const providers = captured!['providers'] as Array<Record<string, unknown>>;
    const or = providers.find((p) => p['id'] === 'openrouter')!;
    expect(or['model']).toBe('qwen/qwen3-coder');
    expect(or['context_tokens']).toBe(262144);
  });

  it('save rejects an active remote provider with neither model nor key', async () => {
    let invoked = false;
    mockTauri.invokeHandler = async (cmd: string) => {
      if (cmd === 'update_llm_config') invoked = true;
      return undefined;
    };
    let emitted = '';
    component.errorOccurred.subscribe((msg: string) => (emitted = msg));

    component.toggleExtraExpanded(component.extraProviders()[0]);
    component.selectExtraProvider(component.extraProviders()[0]);
    await component.saveConfig();

    expect(invoked).toBe(false);
    expect(emitted).toContain('requires an API key');
  });

  it('save accepts a keyed remote provider without a model (backend auto-defaults, ADR-088 §8)', async () => {
    let captured: Record<string, unknown> | null = null;
    mockTauri.invokeHandler = async (cmd: string, args?: Record<string, unknown>) => {
      if (cmd === 'update_llm_config') captured = args?.['update'] as Record<string, unknown>;
      if (cmd === 'discover_llm_models') {
        return { models: [{ id: 'anthropic/claude-sonnet-5' }] };
      }
      return undefined;
    };
    let emitted = '';
    component.errorOccurred.subscribe((msg: string) => (emitted = msg));

    const row = component.extraProviders()[0];
    component.toggleExtraExpanded(row);
    component.selectExtraProvider(row);
    component.onExtraKeyInput(row, 'sk-or-fresh-key');
    fixture.detectChanges();
    expect(component['canSave']()).toBe(true);
    await component.saveConfig();

    expect(emitted).toBe('');
    expect(captured).not.toBeNull();
    const providers = captured!['providers'] as Array<Record<string, unknown>>;
    const or = providers.find((p) => p['id'] === 'openrouter')!;
    expect(or['model'] ?? null).toBeNull();
  });

  it('loadConfig never adopts a foreign model under the anthropic card (F1)', async () => {
    mockTauri.invokeHandler = async (cmd: string, args?: Record<string, unknown>) => {
      switch (cmd) {
        case 'get_llm_config':
          return {
            provider: 'anthropic',
            model: 'nex-agi/nex-n2-pro:free',
            base_url: null,
            default_base_url: null,
            providers: [
              { id: 'anthropic', kind: 'anthropic_oauth', model: 'nex-agi/nex-n2-pro:free' },
            ],
            active: { provider_id: 'anthropic', model: 'nex-agi/nex-n2-pro:free' },
          };
        case 'list_anthropic_models':
          return TEST_ANTHROPIC_MODELS;
        case 'get_default_base_url':
          return DEFAULT_BASE_URLS[(args?.['provider'] as string) ?? ''] ?? null;
        default:
          return undefined;
      }
    };
    component.ngOnInit();
    await fixture.whenStable();
    await flushMicrotasks();

    expect(component['loadedAnthropicModel']).toBeNull();
    expect(component.model()).toBe('');
  });

  it('selectExtraProvider snapshots a freshly-edited anthropic model (F2/a1)', () => {
    component.provider.set('anthropic');
    component.selectedTarget.set('anthropic');
    component.model.set('claude-opus-4-8');
    component.selectExtraProvider(component.extraProviders()[0]);
    expect(component['loadedAnthropicModel']).toBe('claude-opus-4-8');
  });

  it('onProviderChange snapshots the anthropic model when leaving the card (S4)', async () => {
    component.model.set('claude-opus-4-8');

    component.provider.set('local');
    await component.onProviderChange();

    expect(component['loadedAnthropicModel']).toBe('claude-opus-4-8');
  });

  it('onProviderChange never snapshots a foreign model from the anthropic card (S4)', async () => {
    component['loadedAnthropicModel'] = 'claude-opus-4-8';
    component.model.set('vendor/foreign-model');

    component.provider.set('local');
    await component.onProviderChange();

    expect(component['loadedAnthropicModel']).toBe('claude-opus-4-8');
  });

  it('narrows an unknown persisted flat provider to the local card (typed domain)', async () => {
    mockTauri.invokeHandler = async (cmd: string) => {
      if (cmd === 'get_llm_config')
        return { provider: 'mystery-llm', model: null, base_url: null, default_base_url: null };
      if (cmd === 'list_anthropic_models') return TEST_ANTHROPIC_MODELS;
      return undefined;
    };

    component.ngOnInit();
    await fixture.whenStable();
    await flushMicrotasks();

    expect(component.provider()).toBe('local');
    expect(component.selectedTarget()).toBe('local');
  });

  it('narrows a legacy generated openrouter id onto its fixed row by kind', async () => {
    mockTauri.invokeHandler = async (cmd: string) => {
      switch (cmd) {
        case 'get_llm_config':
          return {
            provider: 'openrouter-2',
            model: 'z-ai/glm-5.2',
            base_url: null,
            default_base_url: null,
            providers: [
              { id: 'anthropic', kind: 'anthropic_oauth', model: null },
              {
                id: 'openrouter-2',
                kind: 'open_router',
                model: 'z-ai/glm-5.2',
                has_api_key: true,
              },
            ],
            active: { provider_id: 'openrouter-2', model: 'z-ai/glm-5.2' },
          };
        case 'list_anthropic_models':
          return TEST_ANTHROPIC_MODELS;
        case 'discover_llm_models':
          return { models: [{ id: 'z-ai/glm-5.2', context_tokens: 200000 }] };
        default:
          return undefined;
      }
    };

    component.ngOnInit();
    await fixture.whenStable();
    await flushMicrotasks();

    expect(component.provider()).toBe('openrouter');
    expect(component.selectedTarget()).toBe('openrouter');
    expect(component.extraProviders()[0].model).toBe('z-ai/glm-5.2');
  });

  it('reload after OpenRouter-active save does not poison the anthropic card (F-5/b2)', async () => {
    mockTauri.invokeHandler = async (cmd: string, args?: Record<string, unknown>) => {
      switch (cmd) {
        case 'get_llm_config':
          return {
            provider: 'anthropic',
            model: null,
            base_url: null,
            default_base_url: null,
            providers: [
              { id: 'anthropic', kind: 'anthropic_oauth', model: null },
              { id: 'openrouter', kind: 'open_router', model: 'z-ai/glm-5.2', has_api_key: true },
            ],
            active: { provider_id: 'openrouter', model: 'z-ai/glm-5.2' },
          };
        case 'list_anthropic_models':
          return TEST_ANTHROPIC_MODELS;
        case 'get_default_base_url':
          return DEFAULT_BASE_URLS[(args?.['provider'] as string) ?? ''] ?? null;
        default:
          return undefined;
      }
    };
    component.ngOnInit();
    await fixture.whenStable();
    await flushMicrotasks();

    expect(component['loadedAnthropicModel']).toBeNull();
    component.provider.set('anthropic');
    component.selectedTarget.set('anthropic');
    const built = component['buildProviderSet'](false);
    const anthropic = built.find((p) => p.id === 'anthropic');
    expect(anthropic?.model ?? null).toBeNull();
  });

  it('loadConfig: entry model wins over a disagreeing active.model (CR#2)', async () => {
    mockTauri.invokeHandler = async (cmd: string, args?: Record<string, unknown>) => {
      switch (cmd) {
        case 'get_llm_config':
          return {
            provider: 'openrouter',
            model: 'z-ai/glm-5.2',
            base_url: null,
            default_base_url: null,
            providers: [
              { id: 'anthropic', kind: 'anthropic_oauth', model: null },
              { id: 'openrouter', kind: 'open_router', model: 'z-ai/glm-5.2', has_api_key: true },
            ],
            active: { provider_id: 'openrouter', model: 'stale/old-model' },
          };
        case 'list_anthropic_models':
          return TEST_ANTHROPIC_MODELS;
        case 'get_default_base_url':
          return DEFAULT_BASE_URLS[(args?.['provider'] as string) ?? ''] ?? null;
        default:
          return undefined;
      }
    };
    component.ngOnInit();
    await fixture.whenStable();
    await flushMicrotasks();

    const row = component.extraProviders().find((p) => p.id === 'openrouter');
    expect(row?.model).toBe('z-ai/glm-5.2');
  });

  it('save hot-reloads the proxy when the active selection is unchanged', async () => {
    const calls: string[] = [];
    mockTauri.invokeHandler = async (cmd: string) => {
      calls.push(cmd);
      if (cmd === 'get_auth_status')
        return { api_key_configured: false, provider_configured: true };
      if (cmd === 'discover_llm_models') {
        return { models: [{ id: 'llama3.3' }] };
      }
      return undefined;
    };
    const projectState = TestBed.inject(ProjectStateService);
    projectState.status.set('ready');
    const restartSpy = vi.spyOn(projectState, 'requestRestart');
    fixture.componentRef.setInput('activeProject', 'proj');
    TestBed.inject(ProjectStateService).activeProject.set('proj');

    component.provider.set('anthropic');
    component.selectedTarget.set('anthropic');
    component['loadedActiveKey'] = component['computeActiveKey'](
      'anthropic',
      null,
      component['buildProviderSet'](false)
    );
    await component.saveConfig();

    expect(calls).toContain('restart_llm_proxy');
    expect(restartSpy).not.toHaveBeenCalled();

    calls.length = 0;
    component.provider.set('local');
    component.selectedTarget.set('local');
    component.baseUrl.set('http://localhost:11434');
    component['loadedLocalEntry'] = {
      id: 'local',
      kind: 'local',
      base_url: 'http://localhost:11434',
      model: 'llama3.3',
      has_api_key: false,
      context_tokens: null,
      has_custom_headers: false,
    };
    await component.saveConfig();
    expect(calls).not.toContain('restart_llm_proxy');
    expect(restartSpy).toHaveBeenCalled();
  });

  it('base-url-only save on a DOWN stack requests a restart, not a hot-reload', async () => {
    const calls: string[] = [];
    mockTauri.invokeHandler = async (cmd: string) => {
      calls.push(cmd);
      if (cmd === 'get_auth_status')
        return { api_key_configured: false, provider_configured: true };
      return undefined;
    };
    const projectState = TestBed.inject(ProjectStateService);
    projectState.status.set('no_provider');
    const restartSpy = vi.spyOn(projectState, 'requestRestart');
    fixture.componentRef.setInput('activeProject', 'proj');
    TestBed.inject(ProjectStateService).activeProject.set('proj');

    component.provider.set('anthropic');
    component.selectedTarget.set('anthropic');
    component['loadedActiveKey'] = component['computeActiveKey'](
      'anthropic',
      null,
      component['buildProviderSet'](false)
    );
    await component.saveConfig();

    expect(calls).not.toContain('restart_llm_proxy');
    expect(restartSpy).toHaveBeenCalled();
  });

  it('computeActiveKey distinguishes kind and custom-headers (R6)', () => {
    const base = [
      { id: 'local', kind: 'local' as const, model: 'qwen3', has_custom_headers: false },
    ];
    const withHeaders = [
      { id: 'local', kind: 'local' as const, model: 'qwen3', has_custom_headers: true },
    ];
    const k1 = component['computeActiveKey']('local', 'qwen3', base);
    const k2 = component['computeActiveKey']('local', 'qwen3', withHeaders);
    expect(k1).not.toBe(k2);
    expect(component['computeActiveKey']('local', 'qwen3', base)).toBe(k1);
    const oauth = [{ id: 'anthropic', kind: 'anthropic_oauth' as const }];
    const apikey = [{ id: 'anthropic', kind: 'anthropic_api_key' as const }];
    expect(component['computeActiveKey']('anthropic', null, oauth)).not.toBe(
      component['computeActiveKey']('anthropic', null, apikey)
    );
    const url1 = [
      { id: 'local', kind: 'local' as const, model: 'qwen3', base_url: 'http://a:9000' },
    ];
    const url2 = [
      { id: 'local', kind: 'local' as const, model: 'qwen3', base_url: 'http://b:9000' },
    ];
    expect(component['computeActiveKey']('local', 'qwen3', url1)).toBe(
      component['computeActiveKey']('local', 'qwen3', url2)
    );
  });

  function setupLocalLoadedConfig(mockTauri: MockTauriService): void {
    mockTauri.invokeHandler = async (cmd: string) => {
      switch (cmd) {
        case 'get_llm_config':
          return {
            provider: 'local',
            model: 'llama3.3',
            base_url: 'http://host.docker.internal:11434',
            default_base_url: 'http://host.docker.internal:11434',
            providers: [
              {
                id: 'local',
                kind: 'local',
                base_url: 'http://host.docker.internal:11434',
                model: 'llama3.3',
              },
            ],
            active: { provider_id: 'local', model: 'llama3.3' },
          };
        case 'get_auth_status':
          return { api_key_configured: false, provider_configured: true };
        case 'list_anthropic_models':
          return [];
        case 'discover_llm_models':
          throw new Error('offline');
        default:
          return undefined;
      }
    };
  }

  it('no_op_load_keeps_save_disabled_for_already_configured_local', async () => {
    setupLocalLoadedConfig(mockTauri);

    component.ngOnInit();
    await fixture.whenStable();
    fixture.detectChanges();

    const btn = fixture.nativeElement.querySelector('[data-testid="settings-llm-save"]');
    expect(btn.disabled).toBe(true);
  });

  it('editing_local_base_url_enables_save', async () => {
    setupLocalLoadedConfig(mockTauri);

    component.ngOnInit();
    await fixture.whenStable();
    fixture.detectChanges();
    expect(fixture.nativeElement.querySelector('[data-testid="settings-llm-save"]').disabled).toBe(
      true
    );

    const input = fixture.nativeElement.querySelector(
      '[data-testid="settings-llm-base-url"]'
    ) as HTMLInputElement;
    input.value = 'http://host.docker.internal:1234';
    input.dispatchEvent(new Event('input'));
    fixture.detectChanges();

    const btn = fixture.nativeElement.querySelector('[data-testid="settings-llm-save"]');
    expect(btn.disabled).toBe(false);
  });

  it('editing_an_active_extra_row_key_enables_save', async () => {
    mockTauri.invokeHandler = async (cmd: string) => {
      switch (cmd) {
        case 'get_llm_config':
          return {
            provider: 'anthropic',
            model: null,
            base_url: null,
            default_base_url: null,
            providers: [
              { id: 'anthropic', kind: 'anthropic_oauth', has_api_key: false },
              { id: 'openrouter', kind: 'open_router', model: 'deepseek/v4', has_api_key: true },
            ],
            active: { provider_id: 'openrouter', model: 'deepseek/v4' },
          };
        case 'get_auth_status':
          return { api_key_configured: false, provider_configured: true };
        case 'list_anthropic_models':
          return [];
        case 'discover_llm_models':
          throw new Error('offline');
        default:
          return undefined;
      }
    };

    component.ngOnInit();
    await fixture.whenStable();
    fixture.detectChanges();
    expect(fixture.nativeElement.querySelector('[data-testid="settings-llm-save"]').disabled).toBe(
      true
    );

    const row = component.extraProviders().find((p) => p.id === 'openrouter')!;
    component.onExtraKeyInput(row, 'sk-or-new');
    fixture.detectChanges();

    const btn = fixture.nativeElement.querySelector('[data-testid="settings-llm-save"]');
    expect(btn.disabled).toBe(false);
  });

  it('switching_to_a_different_already_valid_provider_enables_save', async () => {
    mockTauri.invokeHandler = async (cmd: string) => {
      switch (cmd) {
        case 'get_llm_config':
          return {
            provider: 'anthropic',
            model: null,
            base_url: null,
            default_base_url: 'http://host.docker.internal:11434',
            providers: [
              { id: 'anthropic', kind: 'anthropic_oauth', has_api_key: false },
              {
                id: 'local',
                kind: 'local',
                base_url: 'http://host.docker.internal:11434',
                model: 'llama3.3',
              },
            ],
            active: { provider_id: 'anthropic', model: null },
          };
        case 'get_auth_status':
          return { api_key_configured: false, oauth_authenticated: true };
        case 'list_anthropic_models':
          return [];
        case 'discover_llm_models':
          throw new Error('offline');
        default:
          return undefined;
      }
    };

    component.ngOnInit();
    await fixture.whenStable();
    fixture.detectChanges();
    expect(fixture.nativeElement.querySelector('[data-testid="settings-llm-save"]').disabled).toBe(
      true
    );

    await component.selectProvider('local');
    fixture.detectChanges();

    const btn = fixture.nativeElement.querySelector('[data-testid="settings-llm-save"]');
    expect(btn.disabled).toBe(false);
  });

  it('save_then_reload_then_no_edit_ends_with_save_disabled_again', async () => {
    setupLocalLoadedConfig(mockTauri);

    component.ngOnInit();
    await fixture.whenStable();
    fixture.detectChanges();
    expect(fixture.nativeElement.querySelector('[data-testid="settings-llm-save"]').disabled).toBe(
      true
    );

    component['onBaseUrlInput']('http://host.docker.internal:9999');
    fixture.detectChanges();
    expect(fixture.nativeElement.querySelector('[data-testid="settings-llm-save"]').disabled).toBe(
      false
    );

    let invokedArgs: Record<string, unknown> = {};
    mockTauri.invokeHandler = async (cmd: string, args?: Record<string, unknown>) => {
      if (cmd === 'update_llm_config') {
        invokedArgs = args ?? {};
        return undefined;
      }
      if (cmd === 'get_auth_status')
        return { api_key_configured: false, provider_configured: true };
      if (cmd === 'discover_llm_models') {
        return { models: [{ id: 'llama3.3' }] };
      }
      return undefined;
    };

    await component.saveConfig();
    expect((invokedArgs['update'] as Record<string, unknown>)['base_url']).toBe(
      'http://host.docker.internal:9999'
    );
    const update = invokedArgs['update'] as Record<string, unknown>;
    const providers = update['providers'] as Array<Record<string, unknown>>;
    expect(providers.find((p) => p['id'] === 'local')?.['model']).toBe('llama3.3');
    fixture.detectChanges();

    const btn = fixture.nativeElement.querySelector('[data-testid="settings-llm-save"]');
    expect(btn.disabled).toBe(true);
  });

  it('loads auth status and renders the connected pills', async () => {
    mockTauri.invokeHandler = async (cmd: string) => {
      if (cmd === 'get_auth_status') {
        return { api_key_configured: false, oauth_authenticated: true, provider_configured: true };
      }
      return undefined;
    };
    fixture.componentRef.setInput('activeProject', 'proj');
    fixture.detectChanges();
    await flushMicrotasks();
    fixture.detectChanges();

    expect(component.oauthAuthenticated()).toBe(true);
    const el: HTMLElement = fixture.nativeElement;
    expect(el.querySelector('[data-testid="auth-status-value"]')?.textContent).toContain(
      'connected'
    );
    expect(el.querySelector('[data-testid="auth-status-method"]')?.textContent).toContain('oauth');
  });

  it('falls back oauth_sign_in to verified from oauth_authenticated when the field is absent', async () => {
    mockTauri.invokeHandler = async (cmd: string) => {
      if (cmd === 'get_auth_status') {
        return { api_key_configured: false, oauth_authenticated: true, provider_configured: true };
      }
      return undefined;
    };
    fixture.componentRef.setInput('activeProject', 'proj');
    fixture.detectChanges();
    await flushMicrotasks();
    fixture.detectChanges();

    expect(component.oauthSignIn()).toBe('verified');
  });

  it('falls back oauth_sign_in to none from oauth_authenticated when the field is absent', async () => {
    mockTauri.invokeHandler = async (cmd: string) => {
      if (cmd === 'get_auth_status') {
        return { api_key_configured: false, oauth_authenticated: false, provider_configured: true };
      }
      return undefined;
    };
    fixture.componentRef.setInput('activeProject', 'proj');
    fixture.detectChanges();
    await flushMicrotasks();
    fixture.detectChanges();

    expect(component.oauthSignIn()).toBe('none');
  });

  it('passes the full auth-status payload including oauth_sign_in to applyAuthStatus', async () => {
    const payload = {
      api_key_configured: false,
      oauth_authenticated: false,
      oauth_sign_in: 'saved_unverified',
      provider_configured: true,
    };
    mockTauri.invokeHandler = async (cmd: string) => {
      if (cmd === 'get_auth_status') return payload;
      return undefined;
    };
    const projectState = TestBed.inject(ProjectStateService);
    const applySpy = vi.spyOn(projectState, 'applyAuthStatus');
    fixture.componentRef.setInput('activeProject', 'proj');
    TestBed.inject(ProjectStateService).activeProject.set('proj');
    fixture.detectChanges();
    await flushMicrotasks();

    expect(applySpy).toHaveBeenCalledWith(payload);
  });

  it('saves and removes the anthropic api key via the secrets commands', async () => {
    const calls: Array<[string, Record<string, unknown> | undefined]> = [];
    mockTauri.invokeHandler = async (cmd: string, args?: Record<string, unknown>) => {
      calls.push([cmd, args]);
      if (cmd === 'get_auth_status') {
        return { api_key_configured: true, oauth_authenticated: false, provider_configured: true };
      }
      return undefined;
    };
    fixture.componentRef.setInput('activeProject', 'proj');
    component.anthropicApiKeyInput.set('sk-ant-test');

    await component.saveAnthropicApiKey();
    expect(calls.some(([c, a]) => c === 'save_api_key' && a?.['apiKey'] === 'sk-ant-test')).toBe(
      true
    );
    expect(component.anthropicApiKeyInput()).toBe('');
    expect(component.apiKeyConfigured()).toBe(true);

    await component.deleteAnthropicApiKey();
    expect(calls.some(([c]) => c === 'delete_api_key')).toBe(true);
  });

  it.each([
    [true, [['proj']]],
    [false, []],
  ])(
    'asks for one restart per anthropic key save and delete when the backend reports %s',
    async (needsRestart, expectedRequests) => {
      const calls: string[] = [];
      mockTauri.invokeHandler = async (cmd: string) => {
        calls.push(cmd);
        if (cmd === 'save_api_key' || cmd === 'delete_api_key') {
          return { needs_restart: needsRestart, restage_error: null };
        }
        if (cmd === 'get_auth_status') {
          return {
            api_key_configured: true,
            oauth_authenticated: false,
            provider_configured: true,
          };
        }
        return undefined;
      };
      const projectState = TestBed.inject(ProjectStateService);
      const requestSpy = vi.spyOn(projectState, 'requestRestartFor');
      fixture.componentRef.setInput('activeProject', 'proj');

      component.anthropicApiKeyInput.set('sk-ant-test');
      calls.length = 0;
      await component.saveAnthropicApiKey();
      expect(requestSpy.mock.calls).toEqual(expectedRequests);
      expect(calls.includes('get_llm_config')).toBe(needsRestart);

      requestSpy.mockClear();
      calls.length = 0;
      await component.deleteAnthropicApiKey();
      expect(requestSpy.mock.calls).toEqual(expectedRequests);
      expect(calls.includes('get_llm_config')).toBe(needsRestart);
    }
  );

  it('keeps a saved anthropic key, shows the restage error and asks for the restart when the containers could not be updated', async () => {
    const restageError =
      'The change is saved on this computer, but the running containers could not be updated.';
    const calls: string[] = [];
    mockTauri.invokeHandler = async (cmd: string) => {
      calls.push(cmd);
      if (cmd === 'save_api_key' || cmd === 'delete_api_key') {
        return { needs_restart: true, restage_error: restageError };
      }
      if (cmd === 'get_auth_status') {
        return { api_key_configured: true, oauth_authenticated: false, provider_configured: true };
      }
      return undefined;
    };
    const errors: string[] = [];
    component.errorOccurred.subscribe((m: string) => errors.push(m));
    const requestSpy = vi.spyOn(TestBed.inject(ProjectStateService), 'requestRestartFor');
    fixture.componentRef.setInput('activeProject', 'proj');
    component.anthropicApiKeyInput.set('sk-ant-test');

    await component.saveAnthropicApiKey();

    expect(errors).toContain(restageError);
    expect(requestSpy.mock.calls).toEqual([['proj']]);
    expect(calls).toContain('get_auth_status');
    expect(component.anthropicApiKeySaved()).toBe(true);

    errors.length = 0;
    requestSpy.mockClear();
    await component.deleteAnthropicApiKey();

    expect(errors).toContain(restageError);
    expect(requestSpy.mock.calls).toEqual([['proj']]);
  });

  it('saves the rest of the form and asks for a full restart when a provider key could not be restaged', async () => {
    const restageError =
      'The change is saved on this computer, but the running containers could not be updated.';
    const calls: string[] = [];
    mockTauri.invokeHandler = async (cmd: string) => {
      calls.push(cmd);
      if (cmd === 'set_llm_provider_key') return restageError;
      if (cmd === 'get_auth_status') {
        return { api_key_configured: false, provider_configured: true };
      }
      return undefined;
    };
    const errors: string[] = [];
    component.errorOccurred.subscribe((m: string) => errors.push(m));
    const requestSpy = vi.spyOn(TestBed.inject(ProjectStateService), 'requestRestartFor');
    fixture.componentRef.setInput('activeProject', 'proj');
    component.provider.set('anthropic');
    component.selectedTarget.set('anthropic');
    component.toggleExtraExpanded(component.extraProviders()[0]);
    component.onExtraKeyInput(component.extraProviders()[0], 'sk-or-v1-fresh');

    await component.saveConfig();

    expect(calls.indexOf('set_llm_provider_key')).toBeLessThan(calls.indexOf('update_llm_config'));
    expect(calls).toContain('update_llm_config');
    expect(requestSpy.mock.calls).toEqual([['proj']]);
    expect(errors).toContain(restageError);
    expect(component.saved()).toBe(true);
  });

  it('asks for the restart after the saved key settles a project without a provider', async () => {
    mockTauri.invokeHandler = async (cmd: string) => {
      if (cmd === 'save_api_key') return { needs_restart: true, restage_error: null };
      if (cmd === 'get_auth_status') {
        return {
          api_key_configured: true,
          oauth_authenticated: false,
          needs_anthropic_auth: false,
          provider_configured: true,
        };
      }
      return undefined;
    };
    const projectState = TestBed.inject(ProjectStateService);
    projectState.activeProject.set('proj');
    projectState.status.set('no_provider');
    fixture.componentRef.setInput('activeProject', 'proj');
    component.anthropicApiKeyInput.set('sk-ant-test');

    await component.saveAnthropicApiKey();

    expect(projectState.status()).toBe('ready');
    expect(projectState.needsRestart).toBe(true);
  });

  it('refreshes auth status when the oauth terminal completes', async () => {
    let statusCalls = 0;
    mockTauri.invokeHandler = async (cmd: string) => {
      if (cmd === 'get_auth_status') {
        statusCalls += 1;
        return { api_key_configured: false, oauth_authenticated: true, provider_configured: true };
      }
      return undefined;
    };
    fixture.componentRef.setInput('activeProject', 'proj');

    await component.onOAuthDone(true);
    expect(statusCalls).toBeGreaterThan(0);
    expect(component.oauthAuthenticated()).toBe(true);
  });

  it('renders the not-configured pill when neither auth method is set up', async () => {
    mockTauri.invokeHandler = async (cmd: string) => {
      if (cmd === 'get_auth_status') {
        return { api_key_configured: false, oauth_authenticated: false, provider_configured: true };
      }
      return undefined;
    };
    fixture.componentRef.setInput('activeProject', 'proj');
    fixture.detectChanges();
    await flushMicrotasks();
    fixture.detectChanges();

    const el: HTMLElement = fixture.nativeElement;
    expect(el.querySelector('[data-testid="auth-status-value"]')?.textContent).toContain(
      'not configured'
    );
    expect(el.querySelector('[data-testid="auth-status-method"]')).toBeNull();
  });

  it('renders the saved-unverified pill when a saved sign-in could not be verified', async () => {
    mockTauri.invokeHandler = async (cmd: string) => {
      if (cmd === 'get_auth_status') {
        return {
          api_key_configured: false,
          oauth_authenticated: false,
          oauth_sign_in: 'saved_unverified',
          provider_configured: true,
        };
      }
      return undefined;
    };
    fixture.componentRef.setInput('activeProject', 'proj');
    fixture.detectChanges();
    await flushMicrotasks();
    fixture.detectChanges();

    const el: HTMLElement = fixture.nativeElement;
    expect(el.querySelector('[data-testid="auth-status-value"]')?.textContent).toContain(
      'saved sign-in · not verified'
    );
    expect(el.querySelector('[data-testid="auth-status-method"]')).toBeNull();
  });

  it('renders not-configured and the auth terminal when oauth_sign_in is none', async () => {
    mockTauri.invokeHandler = async (cmd: string) => {
      if (cmd === 'get_auth_status') {
        return {
          api_key_configured: false,
          oauth_authenticated: false,
          oauth_sign_in: 'none',
          provider_configured: true,
        };
      }
      return undefined;
    };
    fixture.componentRef.setInput('activeProject', 'proj');
    fixture.detectChanges();
    await flushMicrotasks();
    fixture.detectChanges();

    const el: HTMLElement = fixture.nativeElement;
    expect(el.querySelector('[data-testid="auth-status-value"]')?.textContent).toContain(
      'not configured'
    );
    expect(el.querySelector('app-auth-terminal')).toBeTruthy();
  });

  it('guards the anthropic key commands when no project is active', async () => {
    const calls: string[] = [];
    mockTauri.invokeHandler = async (cmd: string) => {
      calls.push(cmd);
      return undefined;
    };
    fixture.componentRef.setInput('activeProject', null);
    component.anthropicApiKeyInput.set('sk-ant-test');

    await component.saveAnthropicApiKey();
    await component.deleteAnthropicApiKey();

    expect(calls).not.toContain('save_api_key');
    expect(calls).not.toContain('delete_api_key');
  });

  it('emits the error when saving or deleting the anthropic key fails', async () => {
    mockTauri.invokeHandler = async (cmd: string) => {
      if (cmd === 'save_api_key') throw new Error('keychain locked');
      if (cmd === 'delete_api_key') throw new Error('delete failed');
      return undefined;
    };
    const errors: string[] = [];
    component.errorOccurred.subscribe((m: string) => errors.push(m));
    fixture.componentRef.setInput('activeProject', 'proj');
    component.anthropicApiKeyInput.set('sk-ant-test');

    await component.saveAnthropicApiKey();
    expect(errors).toContain('keychain locked');

    await component.deleteAnthropicApiKey();
    expect(errors).toContain('delete failed');
  });

  it('switching activeProject shows checking sign-in… with neither logout nor terminal until the response applies', async () => {
    const deferred = createDeferred<AuthStatusResponse>();
    mockTauri.invokeHandler = async (cmd: string) => {
      if (cmd === 'get_auth_status') return deferred.promise;
      return undefined;
    };
    fixture.componentRef.setInput('activeProject', 'proj');
    fixture.detectChanges();

    const el: HTMLElement = fixture.nativeElement;
    expect(el.querySelector('[data-testid="auth-status-value"]')?.textContent).toContain(
      'checking sign-in'
    );
    expect(el.querySelector('[data-testid="settings-oauth-logout"]')).toBeNull();
    expect(el.querySelector('app-auth-terminal')).toBeNull();

    deferred.resolve({
      api_key_configured: false,
      oauth_authenticated: false,
      oauth_sign_in: 'none',
      needs_anthropic_auth: true,
      provider_configured: true,
    });
    await flushMicrotasks();
    fixture.detectChanges();

    expect(el.querySelector('[data-testid="auth-status-value"]')?.textContent).toContain(
      'not configured'
    );
    expect(el.querySelector('app-auth-terminal')).toBeTruthy();
  });

  it('drops a late response for the previous project once a newer project is active', async () => {
    const projA = createDeferred<AuthStatusResponse>();
    const projB = createDeferred<AuthStatusResponse>();
    const responses: Record<string, Promise<AuthStatusResponse>> = {
      a: projA.promise,
      b: projB.promise,
    };
    mockTauri.invokeHandler = async (cmd: string, args?: Record<string, unknown>) => {
      if (cmd === 'get_auth_status') return responses[args?.['project'] as string];
      return undefined;
    };
    const projectState = TestBed.inject(ProjectStateService);
    const applySpy = vi.spyOn(projectState, 'applyAuthStatus');

    fixture.componentRef.setInput('activeProject', 'a');
    fixture.detectChanges();
    projectState.activeProject.set('b');
    fixture.componentRef.setInput('activeProject', 'b');
    fixture.detectChanges();

    projB.resolve({
      api_key_configured: false,
      oauth_authenticated: false,
      oauth_sign_in: 'none',
      needs_anthropic_auth: true,
      provider_configured: true,
    });
    await flushMicrotasks();
    fixture.detectChanges();
    expect(applySpy).toHaveBeenCalledTimes(1);
    applySpy.mockClear();

    projA.resolve({
      api_key_configured: false,
      oauth_authenticated: true,
      oauth_sign_in: 'verified',
      needs_anthropic_auth: true,
      provider_configured: true,
    });
    await flushMicrotasks();
    fixture.detectChanges();

    expect(component.oauthAuthenticated()).toBe(false);
    expect(component.oauthSignIn()).toBe('none');
    expect(applySpy).not.toHaveBeenCalled();
    const el: HTMLElement = fixture.nativeElement;
    expect(el.querySelector('[data-testid="auth-status-value"]')?.textContent).toContain(
      'not configured'
    );
    expect(el.querySelector('app-auth-terminal')).toBeTruthy();
  });

  it('an invoke error while pending renders not configured (no verdict could be taken)', async () => {
    mockTauri.invokeHandler = async (cmd: string) => {
      if (cmd === 'get_auth_status') throw new Error('container not running');
      return undefined;
    };
    fixture.componentRef.setInput('activeProject', 'proj');
    component.ngOnInit();
    await fixture.whenStable();
    fixture.detectChanges();

    expect(component.oauthSignIn()).toBe('none');
    const el: HTMLElement = fixture.nativeElement;
    expect(el.querySelector('[data-testid="auth-status-value"]')?.textContent).toContain(
      'not configured'
    );
    expect(mockLogger.debug).toHaveBeenCalled();
  });

  it('an invoke error after a verdict is already known keeps that verdict', async () => {
    let fail = false;
    mockTauri.invokeHandler = async (cmd: string) => {
      if (cmd === 'get_auth_status') {
        if (fail) throw new Error('container not running');
        return {
          api_key_configured: false,
          oauth_authenticated: false,
          oauth_sign_in: 'saved_unverified',
          needs_anthropic_auth: true,
          provider_configured: true,
        };
      }
      return undefined;
    };
    fixture.componentRef.setInput('activeProject', 'proj');
    component.ngOnInit();
    await fixture.whenStable();
    expect(component.oauthSignIn()).toBe('saved_unverified');

    fail = true;
    await component.loadAuthStatus();

    expect(component.oauthSignIn()).toBe('saved_unverified');
  });

  it('the watcher poll stops once oauthSignIn reaches verified (lastKnown context wiring)', () => {
    vi.useFakeTimers();
    try {
      fixture.componentRef.setInput('activeProject', 'proj');
      const watcher = fixture.debugElement.injector.get(OauthCompletionWatcher);
      watcher.startPoll();
      expect(watcher.isPolling()).toBe(true);

      component.oauthSignIn.set('verified');
      vi.advanceTimersByTime(1500);

      expect(watcher.isPolling()).toBe(false);
    } finally {
      vi.useRealTimers();
    }
  });

  it('the watcher context onVerdict updates the tile for the active project, ignores a stale one', () => {
    fixture.componentRef.setInput('activeProject', 'proj');
    const watcher = fixture.debugElement.injector.get(OauthCompletionWatcher);
    const projectState = TestBed.inject(ProjectStateService);
    projectState.activeProject.set('proj');
    const applySpy = vi.spyOn(projectState, 'applyAuthStatus');
    const status: AuthStatusResponse = {
      api_key_configured: false,
      oauth_authenticated: false,
      oauth_sign_in: 'saved_unverified',
      needs_anthropic_auth: true,
      provider_configured: true,
    };

    watcher['context']?.onVerdict('other-project', status);
    expect(component.oauthSignIn()).toBe('pending');
    expect(applySpy).not.toHaveBeenCalled();

    watcher['context']?.onVerdict('proj', status);
    expect(component.oauthSignIn()).toBe('saved_unverified');
    expect(applySpy).toHaveBeenCalledWith(status);
  });

  it('registers in the dirty registry and unregisters on destroy (SPEED-637)', async () => {
    const registry = TestBed.inject(SettingsDirtyService);
    component.ngOnInit();
    await fixture.whenStable();
    await flushMicrotasks();
    expect(registry.dirtySectionNames()).toEqual([]);
    component.model.set('claude-opus-4-8');
    expect(registry.dirtySectionNames()).toEqual(['LLM provider']);
    fixture.destroy();
    expect(registry.dirtySectionNames()).toEqual([]);
  });

  describe('SPEED-555: test-connection gates Save', () => {
    it('shows the same "test connection" label on the local card and the OpenRouter row', () => {
      component.provider.set('local');
      component.selectedTarget.set('local');
      component.toggleExtraExpanded(component.extraProviders()[0]);
      fixture.detectChanges();
      const localBtn = fixture.nativeElement.querySelector("[data-testid='settings-llm-refresh']");
      const extraBtn = fixture.nativeElement.querySelector(
        "[data-testid='settings-llm-extra-refresh-openrouter']"
      );
      expect(localBtn.textContent.trim()).toBe('\u21BB test connection');
      expect(extraBtn.textContent.trim()).toBe('\u21BB test connection');
    });

    it.each([
      ['offline', 'offline', undefined, 'not reachable'],
      ['unsupported', 'unsupported', undefined, 'does not support model discovery'],
      ['auth', 'auth', undefined, 'check the API key'],
      ['server-error', 'LLM server returned HTTP 500', 500, 'returned HTTP 500'],
    ])(
      'save blocks on a local probe failure (%s) and writes nothing',
      async (reason, message, status, expectedText) => {
        const projectState = TestBed.inject(ProjectStateService);
        const restartSpy = vi.spyOn(projectState, 'requestRestart');
        const restartForSpy = vi.spyOn(projectState, 'requestRestartFor');
        const writes: string[] = [];
        mockTauri.invokeHandler = async (cmd: string) => {
          if (cmd === 'update_llm_config' || cmd === 'restart_llm_proxy') writes.push(cmd);
          if (cmd === 'discover_llm_models') throw new Error(message);
          return undefined;
        };
        component.provider.set('local');
        component.selectedTarget.set('local');
        component.baseUrl.set('http://host.docker.internal:11434');
        component.model.set('llama3.3');

        await component.saveConfig();
        fixture.detectChanges();

        expect(writes).toEqual([]);
        expect(restartSpy).not.toHaveBeenCalled();
        expect(restartForSpy).not.toHaveBeenCalled();
        expect(component.discoveryState()).toMatchObject(
          status ? { kind: 'failed', reason, status } : { kind: 'failed', reason }
        );
        const err = fixture.nativeElement.querySelector(
          "[data-testid='settings-llm-discovery-error']"
        );
        expect(err.textContent).toContain(expectedText);
        expect((err.textContent as string).trim().endsWith('Fix the connection to save.')).toBe(
          true
        );
      }
    );

    it('save blocks when the server lists models but does not answer POST /v1/messages', async () => {
      const projectState = TestBed.inject(ProjectStateService);
      const restartSpy = vi.spyOn(projectState, 'requestRestart');
      const restartForSpy = vi.spyOn(projectState, 'requestRestartFor');
      const writes: string[] = [];
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'update_llm_config' || cmd === 'restart_llm_proxy') writes.push(cmd);
        if (cmd === 'discover_llm_models') {
          return { models: [{ id: 'llama3.3' }], messages_endpoint_ok: false };
        }
        return undefined;
      };
      component.provider.set('local');
      component.selectedTarget.set('local');
      component.baseUrl.set('http://host.docker.internal:11434');
      component.model.set('llama3.3');

      await component.saveConfig();
      fixture.detectChanges();

      expect(writes).toEqual([]);
      expect(restartSpy).not.toHaveBeenCalled();
      expect(restartForSpy).not.toHaveBeenCalled();
      expect(component.discoveryState()).toMatchObject({
        kind: 'failed',
        reason: 'messages-endpoint',
      });
      const warn = fixture.nativeElement.querySelector(
        "[data-testid='settings-llm-messages-endpoint-warning']"
      );
      expect(warn).not.toBeNull();
      expect(warn.textContent).toContain('POST /v1/messages');
      expect((warn.textContent as string).trim().endsWith('Fix the connection to save.')).toBe(
        true
      );
      expect(warn.textContent).not.toContain('Save is allowed');
    });

    it('save skips the probe entirely for an unchanged, already-persisted local config', async () => {
      let discoverCalls = 0;
      let saveInvoked = false;
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'get_llm_config') {
          return {
            provider: 'local',
            model: 'llama3.3',
            base_url: 'http://host.docker.internal:11434',
            default_base_url: 'http://host.docker.internal:11434',
            providers: [
              {
                id: 'local',
                kind: 'local',
                base_url: 'http://host.docker.internal:11434',
                model: 'llama3.3',
              },
            ],
            active: { provider_id: 'local', model: 'llama3.3' },
          };
        }
        if (cmd === 'discover_llm_models') {
          discoverCalls++;
          throw new Error('offline');
        }
        if (cmd === 'update_llm_config') {
          saveInvoked = true;
          return undefined;
        }
        return undefined;
      };

      component.ngOnInit();
      await fixture.whenStable();
      await component.saveConfig();

      expect(discoverCalls).toBe(0);
      expect(saveInvoked).toBe(true);
    });

    it('save reuses a passing button-click test for identical field values', async () => {
      let discoverCalls = 0;
      let saveInvoked = false;
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'discover_llm_models') {
          discoverCalls++;
          return { models: [{ id: 'llama3.3' }] };
        }
        if (cmd === 'update_llm_config') {
          saveInvoked = true;
          return undefined;
        }
        return undefined;
      };
      component.provider.set('local');
      component.baseUrl.set('http://host.docker.internal:11434');
      component.model.set('llama3.3');

      await component.discoverModels(true);
      expect(discoverCalls).toBe(1);

      await component.saveConfig();

      expect(discoverCalls).toBe(1);
      expect(saveInvoked).toBe(true);
    });

    it('editing base_url after a passing test forces a fresh probe at Save', async () => {
      let discoverCalls = 0;
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'discover_llm_models') {
          discoverCalls++;
          return { models: [{ id: 'llama3.3' }] };
        }
        return undefined;
      };
      component.provider.set('local');
      component.baseUrl.set('http://host.docker.internal:11434');
      component.model.set('llama3.3');

      await component.discoverModels(true);
      expect(discoverCalls).toBe(1);

      component['onBaseUrlInput']('http://host.docker.internal:9999');
      component.model.set('llama3.3');
      await component.saveConfig();

      expect(discoverCalls).toBe(2);
    });

    it('editing the api key after a passing test forces a fresh probe at Save', async () => {
      let discoverCalls = 0;
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'discover_llm_models') {
          discoverCalls++;
          return { models: [{ id: 'llama3.3' }] };
        }
        return undefined;
      };
      component.provider.set('local');
      component.baseUrl.set('http://host.docker.internal:11434');
      component.model.set('llama3.3');

      await component.discoverModels(true);
      expect(discoverCalls).toBe(1);

      component['onApiKeyInput']('new-key');
      await component.saveConfig();

      expect(discoverCalls).toBe(2);
    });

    it('local success line names the model count, Messages API status and, for an entry without a stored model, the first probed model (models[0], the Rust auto-default order)', async () => {
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'discover_llm_models') {
          return {
            models: [{ id: 'llama3.3' }, { id: 'qwen2.5' }],
            messages_endpoint_ok: true,
          };
        }
        return undefined;
      };
      component.provider.set('local');
      component.selectedTarget.set('local');
      component.baseUrl.set('http://host.docker.internal:11434');

      await component.discoverModels(true);
      fixture.detectChanges();

      const success = fixture.nativeElement.querySelector(
        "[data-testid='settings-llm-test-success']"
      );
      expect(success).not.toBeNull();
      const text = success.textContent as string;
      expect(text).toContain('Server OK');
      expect(text).toContain('2 models');
      expect(text).toContain('Messages API OK');
      expect(text).toContain('new sessions start on llama3.3');
      expect(
        fixture.nativeElement.querySelector("[data-testid='settings-llm-discovery-error']")
      ).toBeNull();
    });

    it('local success line names the stored entry model over the first probed model (Save passes the entry model through)', async () => {
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'discover_llm_models') {
          return {
            models: [{ id: 'llama3.3' }, { id: 'qwen2.5' }],
            messages_endpoint_ok: true,
          };
        }
        return undefined;
      };
      component.provider.set('local');
      component.selectedTarget.set('local');
      component.baseUrl.set('http://host.docker.internal:11434');
      component['loadedLocalEntry'] = {
        id: 'local',
        kind: 'local',
        base_url: 'http://host.docker.internal:11434',
        model: 'qwen3-coder-30b',
      };

      await component.discoverModels(true);
      fixture.detectChanges();

      const text = fixture.nativeElement.querySelector("[data-testid='settings-llm-test-success']")
        .textContent as string;
      expect(text).toContain('2 models');
      expect(text).toContain('new sessions start on qwen3-coder-30b');
      expect(text).not.toContain('start on llama3.3');
    });

    it('no hint sentence renders under the local fields before a test', () => {
      component.provider.set('local');
      component.selectedTarget.set('local');
      fixture.detectChanges();

      expect(
        fixture.nativeElement.querySelector("[data-testid='settings-llm-test-success']")
      ).toBeNull();
      expect(
        fixture.nativeElement.querySelector("[data-testid='settings-llm-discovery-error']")
      ).toBeNull();
    });

    it('no hint sentence renders under the OpenRouter row before a test', () => {
      component.toggleExtraExpanded(component.extraProviders()[0]);
      fixture.detectChanges();

      expect(
        fixture.nativeElement.querySelector(
          "[data-testid='settings-llm-extra-test-success-openrouter']"
        )
      ).toBeNull();
      expect(fixture.nativeElement.textContent).not.toContain('new sessions start on');
    });

    it('openrouter success line falls back to the SSOT auto-default model id for a row without a stored model, never a literal', async () => {
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'discover_llm_models') {
          return {
            models: [{ id: 'aaa/first-catalog-model' }, { id: 'anthropic/claude-sonnet-5' }],
          };
        }
        if (cmd === 'get_openrouter_default_model') {
          return 'anthropic/claude-sonnet-5';
        }
        return undefined;
      };
      await component['loadOpenrouterDefaultModel']();
      const row = component.extraProviders()[0];
      component.toggleExtraExpanded(row);
      component.onExtraKeyInput(row, 'sk-or-x');
      await component.discoverExtraModels(row);
      fixture.detectChanges();

      const success = fixture.nativeElement.querySelector(
        "[data-testid='settings-llm-extra-test-success-openrouter']"
      );
      expect(success).not.toBeNull();
      const text = success.textContent as string;
      expect(text).toContain('Key OK');
      expect(text).toContain('new sessions start on anthropic/claude-sonnet-5');
      expect(text).not.toContain('aaa/first-catalog-model');
    });

    it('openrouter success line names the stored row model over the SSOT auto-default (a composer pick persists into the entry)', async () => {
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'discover_llm_models') {
          return { models: [{ id: 'anthropic/claude-sonnet-5' }] };
        }
        if (cmd === 'get_openrouter_default_model') {
          return 'anthropic/claude-sonnet-5';
        }
        return undefined;
      };
      await component['loadOpenrouterDefaultModel']();
      const row = component.extraProviders()[0];
      component.toggleExtraExpanded(row);
      component.onExtraKeyInput(row, 'sk-or-x');
      row.model = 'openai/gpt-4o-mini';
      await component.discoverExtraModels(row);
      fixture.detectChanges();

      const text = fixture.nativeElement.querySelector(
        "[data-testid='settings-llm-extra-test-success-openrouter']"
      ).textContent as string;
      expect(text).toContain('Key OK');
      expect(text).toContain('new sessions start on openai/gpt-4o-mini');
      expect(text).not.toContain('anthropic/claude-sonnet-5');
    });

    it('save clicked during a running OpenRouter test joins that test and saves once it passes', async () => {
      let resolveDiscover = null as ((value: unknown) => void) | null;
      let discoverCalls = 0;
      let saveInvoked = false;
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'discover_llm_models') {
          discoverCalls++;
          return new Promise((resolve) => (resolveDiscover = resolve));
        }
        if (cmd === 'update_llm_config') saveInvoked = true;
        return undefined;
      };
      const row = component.extraProviders()[0];
      component.toggleExtraExpanded(row);
      component.selectExtraProvider(row);
      component.onExtraKeyInput(row, 'sk-or-x');

      const test = component.discoverExtraModels(row);
      const save = component.saveConfig();
      await flushMicrotasks();
      expect(saveInvoked).toBe(false);
      expect(resolveDiscover).not.toBeNull();

      if (!resolveDiscover) throw new Error('discover never started');
      resolveDiscover({ models: [{ id: 'anthropic/claude-sonnet-5' }] });
      await Promise.all([test, save]);

      expect(discoverCalls).toBe(1);
      expect(saveInvoked).toBe(true);
    });

    it('save clicked during a running OpenRouter test blocks when that test fails', async () => {
      let rejectDiscover = null as ((reason: unknown) => void) | null;
      let saveInvoked = false;
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'discover_llm_models') {
          return new Promise((_resolve, reject) => (rejectDiscover = reject));
        }
        if (cmd === 'update_llm_config') saveInvoked = true;
        return undefined;
      };
      const row = component.extraProviders()[0];
      component.toggleExtraExpanded(row);
      component.selectExtraProvider(row);
      component.onExtraKeyInput(row, 'sk-or-x');

      const test = component.discoverExtraModels(row);
      const save = component.saveConfig();
      await flushMicrotasks();
      if (!rejectDiscover) throw new Error('discover never started');
      rejectDiscover(new Error('auth'));
      await Promise.all([test, save]);
      fixture.detectChanges();

      expect(saveInvoked).toBe(false);
      expect(component.saving()).toBe(false);
      expect(
        fixture.nativeElement.querySelector(
          "[data-testid='settings-llm-extra-discovery-error-openrouter']"
        )
      ).not.toBeNull();
    });

    it('save during a running OpenRouter test for an older key re-tests the current key first', async () => {
      const probedKeys: unknown[] = [];
      const resolvers: ((value: unknown) => void)[] = [];
      let saveInvoked = false;
      mockTauri.invokeHandler = async (cmd: string, args?: Record<string, unknown>) => {
        if (cmd === 'discover_llm_models') {
          probedKeys.push((args?.['args'] as { apiKey?: string } | undefined)?.apiKey);
          return new Promise((resolve) => resolvers.push(resolve));
        }
        if (cmd === 'update_llm_config') saveInvoked = true;
        return undefined;
      };
      const row = component.extraProviders()[0];
      component.toggleExtraExpanded(row);
      component.selectExtraProvider(row);
      component.onExtraKeyInput(row, 'sk-or-old');

      const test = component.discoverExtraModels(row);
      component.onExtraKeyInput(row, 'sk-or-new');
      const save = component.saveConfig();
      await flushMicrotasks();
      resolvers[0]({ models: [{ id: 'anthropic/claude-sonnet-5' }] });
      await test;
      await vi.waitFor(() => expect(probedKeys).toEqual(['sk-or-old', 'sk-or-new']));
      expect(saveInvoked).toBe(false);

      resolvers[1]({ models: [{ id: 'anthropic/claude-sonnet-5' }] });
      await save;
      expect(saveInvoked).toBe(true);
    });

    it('save during a running local connection test joins it instead of probing twice', async () => {
      const resolvers: ((value: unknown) => void)[] = [];
      let saveInvoked = false;
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'discover_llm_models') return new Promise((resolve) => resolvers.push(resolve));
        if (cmd === 'update_llm_config') saveInvoked = true;
        return undefined;
      };
      component.provider.set('local');
      component.selectedTarget.set('local');
      component.baseUrl.set('http://host.docker.internal:11434');
      component.model.set('llama3.3');

      const test = component.discoverModels(true);
      const save = component.saveConfig();
      await flushMicrotasks();
      expect(resolvers).toHaveLength(1);
      expect(saveInvoked).toBe(false);

      resolvers[0]({ models: [{ id: 'llama3.3' }], messages_endpoint_ok: true });
      await Promise.all([test, save]);
      expect(resolvers).toHaveLength(1);
      expect(saveInvoked).toBe(true);
    });

    it('a superseded local probe cannot overwrite the latest outcome that gates Save', async () => {
      const pending: { resolve: (v: unknown) => void; reject: (e: unknown) => void }[] = [];
      let saveInvoked = false;
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'discover_llm_models') {
          return new Promise((resolve, reject) => pending.push({ resolve, reject }));
        }
        if (cmd === 'update_llm_config') saveInvoked = true;
        return undefined;
      };
      component.provider.set('local');
      component.selectedTarget.set('local');
      component.baseUrl.set('http://host.docker.internal:11434');
      component.model.set('llama3.3');

      const first = component.discoverModels(true);
      const second = component.discoverModels(true);
      await flushMicrotasks();
      pending[1].reject(new Error('offline'));
      await second;
      pending[0].resolve({ models: [{ id: 'llama3.3' }], messages_endpoint_ok: true });
      await first;
      expect(component.discoveryState().kind).toBe('failed');

      const save = component.saveConfig();
      await flushMicrotasks();
      expect(pending).toHaveLength(3);
      expect(saveInvoked).toBe(false);
      pending[2].resolve({ models: [{ id: 'llama3.3' }], messages_endpoint_ok: true });
      await save;
      expect(saveInvoked).toBe(true);
    });

    it('a second test-connection click during a running test starts no second probe', async () => {
      let resolveDiscover = null as ((value: unknown) => void) | null;
      let discoverCalls = 0;
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'discover_llm_models') {
          discoverCalls++;
          return new Promise((resolve) => (resolveDiscover = resolve));
        }
        return undefined;
      };
      const row = component.extraProviders()[0];
      component.toggleExtraExpanded(row);
      component.onExtraKeyInput(row, 'sk-or-x');

      const first = component.discoverExtraModels(row);
      const second = component.discoverExtraModels(row);
      await flushMicrotasks();
      if (!resolveDiscover) throw new Error('discover never started');
      resolveDiscover({ models: [{ id: 'anthropic/claude-sonnet-5' }] });
      await Promise.all([first, second]);

      expect(discoverCalls).toBe(1);
      expect(row.lastTest?.passed).toBe(true);
      expect(row.inFlight).toBeNull();
    });

    it('the anthropic card saves without a connection probe; badges are unchanged', async () => {
      let discoverCalls = 0;
      let saveInvoked = false;
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'discover_llm_models') {
          discoverCalls++;
          throw new Error('offline');
        }
        if (cmd === 'update_llm_config') {
          saveInvoked = true;
          return undefined;
        }
        return undefined;
      };
      component.provider.set('anthropic');
      component.selectedTarget.set('anthropic');
      component.oauthAuthenticated.set(true);
      fixture.detectChanges();
      const readBadges = (): string =>
        Array.from(
          fixture.nativeElement.querySelectorAll(
            "[data-testid='auth-status-value'], [data-testid='auth-status-method']"
          ) as NodeListOf<HTMLElement>
        )
          .map((el) => el.textContent?.trim())
          .join('|');
      const badgesBefore = readBadges();

      await component.saveConfig();

      expect(discoverCalls).toBe(0);
      expect(saveInvoked).toBe(true);
      fixture.detectChanges();
      expect(readBadges()).toBe(badgesBefore);
      expect(badgesBefore).toContain('connected');
    });

    it.each([
      ['auth', 'auth', 'check the API key'],
      ['offline', 'offline', 'check the network connection'],
      ['server-error', 'LLM server returned HTTP 500', 'HTTP 500'],
    ])(
      'save with a changed OpenRouter key blocks on a failing probe (%s) and writes nothing',
      async (_reason, message, expectedText) => {
        const projectState = TestBed.inject(ProjectStateService);
        const restartSpy = vi.spyOn(projectState, 'requestRestart');
        const restartForSpy = vi.spyOn(projectState, 'requestRestartFor');
        const writes: string[] = [];
        mockTauri.invokeHandler = async (cmd: string) => {
          if (cmd === 'update_llm_config' || cmd === 'set_llm_provider_key') writes.push(cmd);
          if (cmd === 'discover_llm_models') throw new Error(message);
          return undefined;
        };
        const row = component.extraProviders()[0];
        component.toggleExtraExpanded(row);
        component.selectExtraProvider(row);
        component.onExtraKeyInput(row, 'sk-or-bad');

        await component.saveConfig();
        fixture.detectChanges();

        expect(writes).toEqual([]);
        expect(restartSpy).not.toHaveBeenCalled();
        expect(restartForSpy).not.toHaveBeenCalled();
        expect(component.saving()).toBe(false);
        const err = fixture.nativeElement.querySelector(
          "[data-testid='settings-llm-extra-discovery-error-openrouter']"
        );
        expect(err).not.toBeNull();
        expect(err.textContent).toContain(expectedText);
        expect(err.textContent).toContain('Fix the connection to save.');
      }
    );

    it('save reuses a passing OpenRouter button test for the identical key', async () => {
      let discoverCalls = 0;
      let saveInvoked = false;
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'discover_llm_models') {
          discoverCalls++;
          return { models: [{ id: 'anthropic/claude-sonnet-5' }] };
        }
        if (cmd === 'update_llm_config') saveInvoked = true;
        return undefined;
      };
      const row = component.extraProviders()[0];
      component.toggleExtraExpanded(row);
      component.selectExtraProvider(row);
      component.onExtraKeyInput(row, 'sk-or-x');

      await component.discoverExtraModels(row);
      expect(discoverCalls).toBe(1);

      await component.saveConfig();

      expect(discoverCalls).toBe(1);
      expect(saveInvoked).toBe(true);
    });

    it('editing the OpenRouter key after a passing test forces a fresh probe at Save', async () => {
      const probedKeys: unknown[] = [];
      let saveInvoked = false;
      mockTauri.invokeHandler = async (cmd: string, args?: Record<string, unknown>) => {
        if (cmd === 'discover_llm_models') {
          probedKeys.push((args?.['args'] as { apiKey?: string } | undefined)?.apiKey);
          return { models: [{ id: 'anthropic/claude-sonnet-5' }] };
        }
        if (cmd === 'update_llm_config') saveInvoked = true;
        return undefined;
      };
      const row = component.extraProviders()[0];
      component.toggleExtraExpanded(row);
      component.selectExtraProvider(row);
      component.onExtraKeyInput(row, 'sk-or-old');

      await component.discoverExtraModels(row);
      component.onExtraKeyInput(row, 'sk-or-new');
      await component.saveConfig();

      expect(probedKeys).toEqual(['sk-or-old', 'sk-or-new']);
      expect(saveInvoked).toBe(true);
    });
  });

  describe('managed by organization policy', () => {
    async function renderWithConfig(config: Record<string, unknown>): Promise<HTMLElement> {
      const handler = mockTauri.invokeHandler;
      mockTauri.invokeHandler = async (cmd: string, args?: Record<string, unknown>) =>
        cmd === 'get_llm_config' ? config : handler?.(cmd, args);
      fixture.detectChanges();
      await flushMicrotasks();
      fixture.detectChanges();
      return fixture.nativeElement;
    }

    const managedConfig = {
      provider: 'anthropic',
      model: null,
      base_url: null,
      default_base_url: null,
      providers: [{ id: 'anthropic', kind: 'anthropic_oauth' }],
      active: null,
      managed_by_policy: true,
    };

    it('shows the notice and only the anthropic card with its auth method switch', async () => {
      const el = await renderWithConfig(managedConfig);

      expect(
        el.querySelector('[data-testid="settings-llm-managed-notice"]')?.textContent
      ).toContain(
        "Managed by your organization. Model traffic goes through your organization's gateway."
      );
      expect(el.querySelector('[data-testid="settings-llm-provider-anthropic"]')).toBeTruthy();
      expect(el.querySelector('[data-testid="settings-auth-method-oauth"]')).toBeTruthy();
      expect(el.querySelector('[data-testid="settings-auth-method-api-key"]')).toBeTruthy();
      expect(el.querySelector('[data-testid="settings-llm-provider-local"]')).toBeNull();
      expect(el.querySelector('[data-testid="settings-llm-extra-openrouter"]')).toBeNull();
    });

    it('shows no notice and keeps every card without the policy field', async () => {
      const unmanagedConfig = Object.fromEntries(
        Object.entries(managedConfig).filter(([key]) => key !== 'managed_by_policy')
      );
      const el = await renderWithConfig(unmanagedConfig);

      expect(el.querySelector('[data-testid="settings-llm-managed-notice"]')).toBeNull();
      expect(el.querySelector('[data-testid="settings-llm-provider-local"]')).toBeTruthy();
      expect(el.querySelector('[data-testid="settings-llm-extra-openrouter"]')).toBeTruthy();
    });
  });
});

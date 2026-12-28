import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest';
import { ComponentFixture, TestBed } from '@angular/core/testing';
import { SecuritySectionComponent } from './security-section.component';
import { TauriService } from '../../services/tauri.service';
import { PendingChangesService } from '../../services/pending-changes.service';
import { ProjectStateService } from '../../services/project-state.service';
import { SettingsDirtyService } from '../settings-dirty.service';
import { MockTauriService } from '../../testing/mock-tauri.service';
import { createDeferred, type Deferred } from '../../testing/deferred';
import type {
  PiiRuleInfo,
  RuleCategories,
  RuleFlags,
  RuleOutput,
  SecurityPolicyResponse,
  SecurityPolicyTemplateInfo,
  SecurityPolicyUpdate,
} from '../../models/security-policy';

/** Every built-in library rule id used across these fixtures (SENSITIVE_FIELD was removed). */
const CATEGORY_IDS = ['EMAIL', 'PHONE_PL', 'PESEL', 'NIP', 'IBAN', 'CARD', 'API_KEY'];

function pair(tokenize: boolean, log = false): RuleFlags {
  return { tokenize, log };
}

function allCategories(overrides: RuleCategories = {}): RuleCategories {
  const base: RuleCategories = {};
  for (const id of CATEGORY_IDS) base[id] = pair(true);
  return { ...base, ...overrides };
}

function categoryList(): PiiRuleInfo[] {
  return CATEGORY_IDS.map((id) => ({ id, display_name: id }));
}

/**
 * Mirrors the backend's `effective_rules` contract: only ids with a flag on appear.
 * @param categories - the rule-id -> flags map to project into resolved rules.
 */
function effectiveRulesFrom(categories: RuleCategories): RuleOutput[] {
  return Object.entries(categories)
    .filter(([, flags]) => flags.tokenize || flags.log)
    .map(([id, flags]) => ({
      id,
      displayName: id,
      patterns: [],
      caseSensitive: true,
      tokenize: flags.tokenize,
      log: flags.log,
    }));
}

function baseTemplates(): SecurityPolicyTemplateInfo[] {
  return [
    {
      id: 'strict',
      name: 'Strict',
      description: 'All categories on.',
      categories: allCategories(),
    },
    {
      id: 'gdpr-art32',
      name: 'GDPR Art. 32',
      description: 'EU PII protection.',
      categories: allCategories({ API_KEY: pair(false) }),
    },
  ];
}

function baseResponse(overrides: Partial<SecurityPolicyResponse> = {}): SecurityPolicyResponse {
  return {
    enabled_policies: ['strict'],
    forced_policies: [],
    effective_rules: effectiveRulesFrom(allCategories()),
    custom_policies: [],
    pii_ner_enabled: false,
    ...overrides,
  };
}

describe('SecuritySectionComponent', () => {
  let component: SecuritySectionComponent;
  let fixture: ComponentFixture<SecuritySectionComponent>;
  let mockTauri: MockTauriService;

  function setup(resp: SecurityPolicyResponse, templates = baseTemplates()): void {
    mockTauri = new MockTauriService();
    mockTauri.invokeHandler = async (cmd: string) => {
      if (cmd === 'list_pii_rules') return categoryList();
      if (cmd === 'list_security_policy_templates') return templates;
      if (cmd === 'get_security_policy') return resp;
      return undefined;
    };
  }

  async function create(): Promise<void> {
    await TestBed.configureTestingModule({
      imports: [SecuritySectionComponent],
      providers: [{ provide: TauriService, useValue: mockTauri }],
    }).compileComponents();
    fixture = TestBed.createComponent(SecuritySectionComponent);
    component = fixture.componentInstance;
  }

  function checkboxEvent(checked: boolean): Event {
    const input = document.createElement('input');
    input.type = 'checkbox';
    input.checked = checked;
    return { target: input } as unknown as Event;
  }

  beforeEach(() => {
    setup(baseResponse());
  });

  afterEach(() => {
    vi.restoreAllMocks();
  });

  it('should create', async () => {
    await create();
    expect(component).toBeTruthy();
  });

  it('loads templates and the current policy on init', async () => {
    await create();
    component.ngOnInit();
    await fixture.whenStable();
    expect(component.templates()).toHaveLength(2);
    expect(component.isBuiltinEnabled('strict')).toBe(true);
    expect(component.isBuiltinEnabled('gdpr-art32')).toBe(false);
    expect(component.effectiveCategories()).toEqual(allCategories());
  });

  it('renders one checklist row per built-in template plus each custom policy', async () => {
    setup(
      baseResponse({
        custom_policies: [
          {
            id: 'my-custom',
            name: 'My Custom',
            categories: allCategories(),
            rules: [],
            keywords: [],
          },
        ],
      })
    );
    await create();
    component.ngOnInit();
    await fixture.whenStable();
    fixture.detectChanges();
    expect(
      fixture.nativeElement.querySelector('[data-testid="security-policy-strict"]')
    ).not.toBeNull();
    expect(
      fixture.nativeElement.querySelector('[data-testid="security-policy-gdpr-art32"]')
    ).not.toBeNull();
    expect(component.customPolicies()).toHaveLength(1);
    const key = component.customPolicies()[0].key;
    expect(
      fixture.nativeElement.querySelector(`[data-testid="security-custom-${key}"]`)
    ).not.toBeNull();
  });

  describe('on-device detector switch', () => {
    it('renders the backend state and sends the user selection on save', async () => {
      setup(baseResponse({ pii_ner_enabled: true }));
      await create();
      component.ngOnInit();
      await fixture.whenStable();
      fixture.detectChanges();
      const checkbox = fixture.nativeElement.querySelector(
        '[data-testid="security-ner-enabled"]'
      ) as HTMLInputElement;
      expect(checkbox.checked).toBe(true);
      expect(checkbox.disabled).toBe(false);

      component.toggleNer(checkboxEvent(false));
      const spy = vi.spyOn(mockTauri, 'invoke');
      await component.save();
      const call = spy.mock.calls.find((c) => c[0] === 'update_security_policy');
      const update = (call?.[1] as { update: SecurityPolicyUpdate }).update;
      expect(update.pii_ner_enabled).toBe(false);
    });

    it('renders the Desert Ant Labs credit and opens it through open_url', async () => {
      setup(baseResponse());
      await create();
      component.ngOnInit();
      await fixture.whenStable();
      fixture.detectChanges();
      const link = fixture.nativeElement.querySelector(
        '[data-testid="security-ner-credit-link"]'
      ) as HTMLAnchorElement;
      expect(link.getAttribute('href')).toBe('https://desertant.com');
      expect(link.textContent).toContain('Desert Ant Labs');
      expect(
        fixture.nativeElement.querySelector('[data-testid="security-ner-credit"]').textContent
      ).toContain('Powered by');

      const spy = vi.spyOn(mockTauri, 'invoke');
      link.click();
      await fixture.whenStable();
      expect(spy).toHaveBeenCalledWith('open_url', { url: 'https://desertant.com' });
    });

    it('surfaces an open_url failure from the Desert Ant Labs credit', async () => {
      setup(baseResponse());
      await create();
      component.ngOnInit();
      await fixture.whenStable();
      fixture.detectChanges();
      const emitted: string[] = [];
      component.errorOccurred.subscribe((m) => emitted.push(m));
      const base = mockTauri.invokeHandler;
      mockTauri.invokeHandler = async (cmd, args) => {
        if (cmd === 'open_url') throw new Error('no browser');
        return base ? base(cmd, args) : undefined;
      };
      const link = fixture.nativeElement.querySelector(
        '[data-testid="security-ner-credit-link"]'
      ) as HTMLAnchorElement;
      link.click();
      await fixture.whenStable();
      expect(component.error()).toBe('no browser');
      expect(emitted).toContain('no browser');
    });
  });

  describe('forced (MDM) policies', () => {
    it('a forced built-in policy is checked, disabled, and shows a badge', async () => {
      setup(baseResponse({ enabled_policies: ['strict'], forced_policies: ['strict'] }));
      await create();
      component.ngOnInit();
      await fixture.whenStable();
      fixture.detectChanges();
      expect(component.isBuiltinEnabled('strict')).toBe(true);
      expect(component.isForced('strict')).toBe(true);
      const checkbox = fixture.nativeElement.querySelector(
        '[data-testid="security-policy-strict"]'
      ) as HTMLInputElement;
      expect(checkbox.checked).toBe(true);
      expect(checkbox.disabled).toBe(true);
      expect(
        fixture.nativeElement.querySelector('[data-testid="security-forced-strict"]')
      ).not.toBeNull();
    });

    it('toggling a forced built-in policy is a no-op', async () => {
      setup(baseResponse({ enabled_policies: ['strict'], forced_policies: ['strict'] }));
      await create();
      component.ngOnInit();
      await fixture.whenStable();
      component.toggleBuiltin('strict', checkboxEvent(false));
      expect(component.isBuiltinEnabled('strict')).toBe(true);
    });
  });

  describe('built-in checklist toggling', () => {
    it('toggling on a non-forced built-in policy enables it', async () => {
      await create();
      component.ngOnInit();
      await fixture.whenStable();
      component.toggleBuiltin('gdpr-art32', checkboxEvent(true));
      expect(component.isBuiltinEnabled('gdpr-art32')).toBe(true);
    });

    it('toggling off an enabled built-in policy disables it', async () => {
      await create();
      component.ngOnInit();
      await fixture.whenStable();
      component.toggleBuiltin('strict', checkboxEvent(false));
      expect(component.isBuiltinEnabled('strict')).toBe(false);
    });
  });

  describe('custom policy rows', () => {
    it('adds and removes a custom policy row', async () => {
      await create();
      component.ngOnInit();
      await fixture.whenStable();
      component.addCustomPolicy();
      expect(component.customPolicies()).toHaveLength(1);
      const key = component.customPolicies()[0].key;
      component.removeCustomPolicy(key);
      expect(component.customPolicies()).toHaveLength(0);
    });

    it('names a custom policy row and toggles its enabled state', async () => {
      await create();
      component.ngOnInit();
      await fixture.whenStable();
      component.addCustomPolicy();
      const key = component.customPolicies()[0].key;
      component.onCustomNameInput(key, 'Employee Roster');
      expect(component.customPolicies()[0].name).toBe('Employee Roster');
      component.toggleCustom(key, checkboxEvent(false));
      expect(component.customPolicies()[0].enabled).toBe(false);
    });

    it('toggles a category tokenize/log pair independently', async () => {
      await create();
      component.ngOnInit();
      await fixture.whenStable();
      component.addCustomPolicy();
      const key = component.customPolicies()[0].key;
      component.onCustomCategoryToggle(key, 'EMAIL', 'tokenize', checkboxEvent(true));
      component.onCustomCategoryToggle(key, 'EMAIL', 'log', checkboxEvent(true));
      const cats = component.customPolicies()[0].categories;
      expect(cats['EMAIL']).toEqual({ tokenize: true, log: true });
      expect(cats['PHONE_PL']).toBeUndefined();
    });
  });

  describe('custom pattern rows', () => {
    it('adds and removes a pattern row on a custom policy', async () => {
      await create();
      component.ngOnInit();
      await fixture.whenStable();
      component.addCustomPolicy();
      const key = component.customPolicies()[0].key;
      component.addPattern(key);
      expect(component.customPolicies()[0].patterns).toHaveLength(1);
      component.removePattern(key, 0);
      expect(component.customPolicies()[0].patterns).toHaveLength(0);
    });

    it('flags a syntactically invalid regex inline and blocks Save', async () => {
      await create();
      component.ngOnInit();
      await fixture.whenStable();
      component.addCustomPolicy();
      const key = component.customPolicies()[0].key;
      component.onCustomNameInput(key, 'Custom');
      component.addPattern(key);
      component.onPatternNameInput(key, 0, 'Bad');
      component.onPatternRegexInput(key, 0, '(unclosed');
      expect(component.patternErrorsFor(key)[0]).not.toBeNull();
      expect(component.canSave()).toBe(false);
    });

    it('accepts a valid regex and clears the row error', async () => {
      await create();
      component.ngOnInit();
      await fixture.whenStable();
      component.addCustomPolicy();
      const key = component.customPolicies()[0].key;
      component.addPattern(key);
      component.onPatternNameInput(key, 0, 'Employee ID');
      component.onPatternRegexInput(key, 0, '\\bEMP-\\d{4,8}\\b');
      expect(component.patternErrorsFor(key)[0]).toBeNull();
    });
  });

  describe('keyword rows', () => {
    it('adds, edits and removes a keyword row on a custom policy', async () => {
      await create();
      component.ngOnInit();
      await fixture.whenStable();
      component.addCustomPolicy();
      const key = component.customPolicies()[0].key;
      component.addKeyword(key);
      component.onKeywordMatchInput(key, 0, 'Coca-Cola');
      component.onKeywordAliasInput(key, 0, 'Brandex');
      component.onKeywordCaseSensitiveToggle(key, 0, checkboxEvent(false));
      expect(component.customPolicies()[0].keywords).toEqual([
        { match: 'Coca-Cola', alias: 'Brandex', caseSensitive: false },
      ]);
      component.removeKeyword(key, 0);
      expect(component.customPolicies()[0].keywords).toHaveLength(0);
    });

    it('flags a too-short match, a malformed alias, and match == alias', async () => {
      await create();
      component.ngOnInit();
      await fixture.whenStable();
      component.addCustomPolicy();
      const key = component.customPolicies()[0].key;
      component.onCustomNameInput(key, 'Brands');
      component.addKeyword(key);
      component.onKeywordMatchInput(key, 0, 'ab');
      component.onKeywordAliasInput(key, 0, 'Brandex');
      expect(component.keywordErrorsFor(key)[0]).toContain('Match');
      component.onKeywordMatchInput(key, 0, 'Coca-Cola');
      component.onKeywordAliasInput(key, 0, '1bad');
      expect(component.keywordErrorsFor(key)[0]).toContain('Alias');
      component.onKeywordAliasInput(key, 0, 'coca-cola');
      expect(component.keywordErrorsFor(key)[0]).toContain('Alias');
      component.onKeywordMatchInput(key, 0, 'Brandex');
      component.onKeywordAliasInput(key, 0, 'brandex');
      expect(component.keywordErrorsFor(key)[0]).toContain('differ');
      expect(component.canSave()).toBe(false);
    });

    it('a valid keyword row clears the error and allows Save', async () => {
      await create();
      component.ngOnInit();
      await fixture.whenStable();
      component.addCustomPolicy();
      const key = component.customPolicies()[0].key;
      component.onCustomNameInput(key, 'Brands');
      component.addKeyword(key);
      component.onKeywordMatchInput(key, 0, 'Coca-Cola');
      component.onKeywordAliasInput(key, 0, 'Brandex');
      expect(component.keywordErrorsFor(key)[0]).toBeNull();
      expect(component.canSave()).toBe(true);
    });

    it('loads keywords from the server response into the form', async () => {
      setup(
        baseResponse({
          custom_policies: [
            {
              id: 'brands',
              name: 'Brands',
              categories: {},
              rules: [],
              keywords: [{ match: 'Coca-Cola', alias: 'Brandex', caseSensitive: false }],
            },
          ],
        })
      );
      await create();
      component.ngOnInit();
      await fixture.whenStable();
      expect(component.customPolicies()[0].keywords).toEqual([
        { match: 'Coca-Cola', alias: 'Brandex', caseSensitive: false },
      ]);
    });
  });

  describe('dirty gating of Save', () => {
    it('the form and Save button are absent until get_security_policy resolves', async () => {
      let pendingPolicy!: Deferred<SecurityPolicyResponse>;
      mockTauri = new MockTauriService();
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'list_pii_rules') return categoryList();
        if (cmd === 'list_security_policy_templates') return baseTemplates();
        if (cmd === 'get_security_policy') {
          pendingPolicy = createDeferred<SecurityPolicyResponse>();
          return pendingPolicy.promise;
        }
        return undefined;
      };
      await create();
      component.ngOnInit();
      fixture.detectChanges();
      expect(component.loaded()).toBe(false);
      expect(component.canSave()).toBe(false);
      expect(fixture.nativeElement.querySelector('[data-testid="security-save"]')).toBeNull();
      pendingPolicy.resolve(baseResponse());
      await new Promise((r) => setTimeout(r, 0));
      fixture.detectChanges();
      expect(component.loaded()).toBe(true);
      expect(fixture.nativeElement.querySelector('[data-testid="security-save"]')).not.toBeNull();
    });

    it('Save starts disabled right after load', async () => {
      await create();
      component.ngOnInit();
      await fixture.whenStable();
      expect(component.canSave()).toBe(false);
    });

    it('toggling a built-in policy enables Save', async () => {
      await create();
      component.ngOnInit();
      await fixture.whenStable();
      component.toggleBuiltin('gdpr-art32', checkboxEvent(true));
      expect(component.canSave()).toBe(true);
    });

    it('an unnamed custom policy row blocks Save', async () => {
      await create();
      component.ngOnInit();
      await fixture.whenStable();
      component.addCustomPolicy();
      expect(component.canSave()).toBe(false);
    });
  });

  describe('save', () => {
    it('sends only built-in ids in policies and full definitions in custom_policies', async () => {
      await create();
      component.ngOnInit();
      await fixture.whenStable();
      component.toggleBuiltin('gdpr-art32', checkboxEvent(true));
      component.addCustomPolicy();
      const key = component.customPolicies()[0].key;
      component.onCustomNameInput(key, 'Employee Roster');
      component.addPattern(key);
      component.onPatternNameInput(key, 0, 'Employee ID');
      component.onPatternRegexInput(key, 0, '\\bEMP-\\d{4,8}\\b');
      component.addKeyword(key);
      component.onKeywordMatchInput(key, 0, 'Coca-Cola');
      component.onKeywordAliasInput(key, 0, 'Brandex');
      const spy = vi.spyOn(mockTauri, 'invoke');
      await component.save();
      const call = spy.mock.calls.find((c) => c[0] === 'update_security_policy');
      expect(call).toBeDefined();
      const update = (call?.[1] as { update: SecurityPolicyUpdate }).update;
      expect(update.policies.sort()).toEqual(['gdpr-art32', 'strict']);
      expect(update.custom_policies).toHaveLength(1);
      expect(update.custom_policies[0].name).toBe('Employee Roster');
      expect(update.custom_policies[0].enabled).toBe(true);
      expect(update.custom_policies[0].custom_patterns).toEqual([
        { display_name: 'Employee ID', pattern: '\\bEMP-\\d{4,8}\\b', case_insensitive: false },
      ]);
      expect(update.custom_policies[0].keywords).toEqual([
        { match: 'Coca-Cola', alias: 'Brandex', caseSensitive: true },
      ]);
    });

    it('never sends a forced policy id, even when it was in enabled_policies', async () => {
      setup(baseResponse({ enabled_policies: ['strict'], forced_policies: ['strict'] }));
      await create();
      component.ngOnInit();
      await fixture.whenStable();
      component.toggleBuiltin('gdpr-art32', checkboxEvent(true));
      const spy = vi.spyOn(mockTauri, 'invoke');
      await component.save();
      const call = spy.mock.calls.find((c) => c[0] === 'update_security_policy');
      expect(call).toBeDefined();
      const update = (call?.[1] as { update: SecurityPolicyUpdate }).update;
      expect(update.policies).toEqual(['gdpr-art32']);
    });

    it('loads and saves the policy of the project it was built for', async () => {
      await create();
      fixture.componentRef.setInput('project', 'proj');
      const spy = vi.spyOn(mockTauri, 'invoke');
      component.ngOnInit();
      await fixture.whenStable();
      component.toggleBuiltin('gdpr-art32', checkboxEvent(true));

      await component.save();

      const projectOf = (cmd: string): unknown[] =>
        spy.mock.calls
          .filter((c) => c[0] === cmd)
          .map((c) => (c[1] as { project?: unknown } | undefined)?.project);
      expect(new Set(projectOf('get_security_policy'))).toEqual(new Set(['proj']));
      expect(projectOf('update_security_policy')).toEqual(['proj']);
    });

    it('refreshes the pending changes on success', async () => {
      await create();
      component.ngOnInit();
      await fixture.whenStable();
      component.toggleBuiltin('gdpr-art32', checkboxEvent(true));
      const spy = vi.spyOn(TestBed.inject(PendingChangesService), 'refresh').mockResolvedValue();
      await component.save();
      expect(spy).toHaveBeenCalledOnce();
      expect(component.saved()).toBe(true);
    });

    it('surfaces a save error and does not refresh the pending changes', async () => {
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'list_pii_rules') return categoryList();
        if (cmd === 'list_security_policy_templates') return baseTemplates();
        if (cmd === 'get_security_policy') return baseResponse();
        if (cmd === 'update_security_policy') throw new Error('save failed');
        return undefined;
      };
      await create();
      component.ngOnInit();
      await fixture.whenStable();
      component.toggleBuiltin('gdpr-art32', checkboxEvent(true));
      const spy = vi.spyOn(TestBed.inject(PendingChangesService), 'refresh').mockResolvedValue();
      await component.save();
      expect(spy).not.toHaveBeenCalled();
      expect(component.saveError()).toBe('save failed');
      fixture.detectChanges();
      expect(
        fixture.nativeElement.querySelector('[data-testid="security-save-error"]')
      ).not.toBeNull();
    });

    it('a save already in flight is not started twice (single-flight)', async () => {
      await create();
      component.ngOnInit();
      await fixture.whenStable();
      component.toggleBuiltin('gdpr-art32', checkboxEvent(true));
      let calls = 0;
      const previous = mockTauri.invokeHandler;
      mockTauri.invokeHandler = async (cmd: string, args?: Record<string, unknown>) => {
        if (cmd === 'update_security_policy') calls += 1;
        return previous ? previous(cmd, args) : undefined;
      };
      const p1 = component.save();
      const p2 = component.save();
      await Promise.all([p1, p2]);
      expect(calls).toBe(1);
    });
  });

  it('reloads the policy when the active project becomes ready', async () => {
    await create();
    component.ngOnInit();
    await fixture.whenStable();
    let calls = 0;
    mockTauri.invokeHandler = async (cmd: string) => {
      if (cmd === 'list_pii_rules') return categoryList();
      if (cmd === 'list_security_policy_templates') return baseTemplates();
      if (cmd === 'get_security_policy') {
        calls += 1;
        return baseResponse({ enabled_policies: ['gdpr-art32'] });
      }
      return undefined;
    };
    const projectState = TestBed.inject(ProjectStateService);
    const readyCb = (projectState as unknown as { readyListeners: Array<() => void> })
      .readyListeners[0];
    expect(readyCb).toBeDefined();
    readyCb();
    await fixture.whenStable();
    expect(calls).toBe(1);
    expect(component.isBuiltinEnabled('gdpr-art32')).toBe(true);
    expect(component.isBuiltinEnabled('strict')).toBe(false);
  });

  it('unsubscribes the project-ready listener on destroy', async () => {
    await create();
    component.ngOnInit();
    await fixture.whenStable();
    const projectState = TestBed.inject(ProjectStateService);
    const before = (projectState as unknown as { readyListeners: unknown[] }).readyListeners.length;
    expect(before).toBeGreaterThan(0);
    component.ngOnDestroy();
    const after = (projectState as unknown as { readyListeners: unknown[] }).readyListeners.length;
    expect(after).toBe(before - 1);
  });

  it('refresh() surfaces an error and emits errorOccurred when loading fails', async () => {
    mockTauri = new MockTauriService();
    mockTauri.invokeHandler = async () => {
      throw new Error('boom');
    };
    await create();
    const emitted: string[] = [];
    component.errorOccurred.subscribe((m) => emitted.push(m));
    component.ngOnInit();
    await fixture.whenStable();
    expect(component.error()).toBe('boom');
    expect(emitted).toContain('boom');
  });

  it('registers in the dirty registry and unregisters on destroy (SPEED-637)', async () => {
    await create();
    const registry = TestBed.inject(SettingsDirtyService);
    component.ngOnInit();
    await fixture.whenStable();
    expect(registry.dirtySectionNames()).toEqual([]);
    component.enabledPolicies.set(new Set());
    expect(registry.dirtySectionNames()).toEqual(['Security']);
    fixture.destroy();
    expect(registry.dirtySectionNames()).toEqual([]);
  });
});

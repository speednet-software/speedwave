import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest';
import { ComponentFixture, TestBed } from '@angular/core/testing';
import { provideRouter, Router } from '@angular/router';
import { BrowserSettingsComponent } from './browser-settings.component';
import { TauriService } from '../../services/tauri.service';
import { ProjectStateService } from '../../services/project-state.service';
import { MockTauriService } from '../../testing/mock-tauri.service';
import type {
  BrowserSettings,
  BrowserSettingsView,
  BrowserShortenedSite,
} from '../../models/browser';

const NOT_COVERED = [
  'A page can contain text written to mislead the agent.',
  'What the agent reads becomes part of the conversation with the model. Other tools (web fetch, commands, other integrations) can send it elsewhere. No browser level blocks that.',
  'Password fields and saved passwords are hidden from the agent, and text that looks like a token or key is masked. Other text on the page is not.',
  "Speedwave's extension, not Chrome, keeps the agent inside the Speedwave tab group.",
  'A page can open new tabs or move to another site on its own. The agent stops reading a tab when it leaves the sites you allowed.',
  'Another extension, such as a password manager, can pause the agent on a page.',
  'With Browse and act, a page can lead the agent to click or type something you did not ask for. Your approval is the check; on Relaxed and on sites where the agent acts without asking, some actions run without it.',
  'The agent recognises buttons that create tokens, keys or invitations by their labels. A button without such a label counts as an ordinary click.',
  'A page can show a token or key in a format Speedwave does not recognise. The agent could use it outside the browser.',
  'An approval for a site until the end of a task also covers other conversations of this project during that time.',
  'With "Show what the agent does" off, the agent acts in tabs you are not looking at.',
  'An Office Script the agent runs can change the whole workbook and send its data to the internet. On Relaxed and on sites where the agent acts without asking, it can run one without your approval.',
];
const NOT_COVERED_CLOSING =
  "To reduce the risk: add only the sites the project needs, use a separate browser profile without your personal accounts, and keep other integrations read-only while the agent works with sensitive pages. On a Mac managed by your organization, Microsoft Single Sign On can sign a separate browser profile in to your work account. Use the agent on a client's systems only where the client's AI rules allow it.";
const FORBIDDEN_WORDS = /\b(safe|secure|protects?)\b/i;

function settings(overrides: Partial<BrowserSettings> = {}): BrowserSettings {
  return {
    level: 'view',
    sites: 'list',
    allowlist: [],
    screenshot: false,
    consent: 'careful',
    sensitive_pages: [],
    show_actions: true,
    ...overrides,
  };
}

function view(overrides: Partial<BrowserSettingsView> = {}): BrowserSettingsView {
  const base = overrides.settings ?? settings();
  return {
    settings: base,
    effective_level: base.level,
    read_only: null,
    pii_policy_active: false,
    organization: { max_level: 'act', relaxed: true, trusted_sites: true, sensitive_pages: [] },
    locks: { relaxed: false, trusted_sites: [] },
    act_available: true,
    shortened_sites: [],
    ...overrides,
  };
}

describe('BrowserSettingsComponent', () => {
  let fixture: ComponentFixture<BrowserSettingsComponent>;
  let current: BrowserSettingsView;
  let calls: Array<{ cmd: string; args?: Record<string, unknown> }>;
  let saveError: string | null;
  let shorten: { from: string; to: BrowserShortenedSite } | null;

  async function settle(): Promise<void> {
    await fixture.whenStable();
    await new Promise((resolve) => setTimeout(resolve, 0));
    fixture.detectChanges();
  }

  async function render(): Promise<HTMLElement> {
    fixture.componentRef.setInput('project', 'demo');
    fixture.detectChanges();
    await settle();
    return fixture.nativeElement as HTMLElement;
  }

  function el(id: string): HTMLElement | null {
    return (fixture.nativeElement as HTMLElement).querySelector(`[data-testid="${id}"]`);
  }

  function saved(): BrowserSettings[] {
    return calls
      .filter((c) => c.cmd === 'set_browser_settings')
      .map((c) => c.args?.['settings'] as BrowserSettings);
  }

  async function check(id: string, on = true): Promise<void> {
    const input = el(id) as HTMLInputElement;
    input.checked = on;
    input.dispatchEvent(new Event('change'));
    await settle();
  }

  beforeEach(async () => {
    current = view();
    calls = [];
    saveError = null;
    shorten = null;
    const tauri = new MockTauriService();
    tauri.invokeHandler = async (cmd, args) => {
      calls.push({ cmd, args });
      switch (cmd) {
        case 'browser_settings':
          return current;
        case 'set_browser_settings': {
          if (saveError) throw new Error(saveError);
          const sent = args?.['settings'] as BrowserSettings;
          const rule = shorten;
          const next = rule
            ? {
                ...sent,
                allowlist: sent.allowlist.map((r) =>
                  r.site === rule.from ? { ...r, site: rule.to.site } : r
                ),
              }
            : sent;
          const shortened =
            rule && sent.allowlist.some((r) => r.site === rule.from) ? [rule.to] : [];
          current = view({
            ...current,
            settings: next,
            effective_level: next.level,
            shortened_sites: shortened,
          });
          return current;
        }
        case 'get_integration_access':
          return { mode: 'full', global_read_only: false, global_locked: false };
        case 'set_integration_access_mode':
          return { mode: args?.['mode'], global_read_only: false, global_locked: false };
        default:
          return undefined;
      }
    };
    await TestBed.configureTestingModule({
      imports: [BrowserSettingsComponent],
      providers: [
        { provide: TauriService, useValue: tauri },
        { provide: ProjectStateService, useValue: { requestRestartFor: vi.fn() } },
        provideRouter([]),
      ],
    }).compileComponents();
    fixture = TestBed.createComponent(BrowserSettingsComponent);
  });

  afterEach(() => {
    fixture.destroy();
  });

  it('reads the settings of its project', async () => {
    await render();
    expect(calls).toContainEqual({ cmd: 'browser_settings', args: { project: 'demo' } });
  });

  it('offers the three levels with their descriptions', async () => {
    await render();
    const control = el('browser-level')?.textContent?.replace(/\s+/g, ' ') ?? '';
    expect(el('browser-level-view-label')?.textContent?.trim()).toBe('View only');
    expect(control).toContain(
      'Reads the tabs you add to the session. Does not open pages or send input.'
    );
    expect(el('browser-level-browse-label')?.textContent?.trim()).toBe('Browse');
    expect(control).toContain(
      'Also opens pages, follows links and scrolls on the allowed sites. Opening a page can change things there: mark a message as read, record a visit, use up a one-time link.'
    );
    expect(el('browser-level-act-label')?.textContent?.trim()).toBe('Browse and act');
    expect(control).toContain(
      'Also clicks, types, chooses options and uploads project files on the allowed sites, signed in as you.'
    );
    expect(control).toContain('+ submits forms');
    expect((el('browser-level-view') as HTMLInputElement).checked).toBe(true);
    expect(el('browser-level-view-state')?.textContent?.trim()).toBe('on');
    expect(el('browser-level-status')).toBeNull();
  });

  it('orders the summary, access, sites, protection and the closed list of limits', async () => {
    current = view({ settings: settings({ level: 'browse' }) });
    await render();
    const order = [
      'browser-summary',
      'browser-access',
      'integration-access',
      'browser-level',
      'browser-sites',
      'browser-protection',
      'browser-not-covered',
    ].map((id) => el(id) as HTMLElement);
    for (let i = 1; i < order.length; i++) {
      expect(
        order[i - 1].compareDocumentPosition(order[i]) & Node.DOCUMENT_POSITION_FOLLOWING,
        `${i}`
      ).toBeTruthy();
    }
    expect(el('browser-access')?.contains(el('integration-access'))).toBe(true);
    expect(el('browser-access')?.querySelector('[data-testid]')?.getAttribute('data-testid')).toBe(
      'integration-access'
    );
  });

  it('sums up what the agent can do in this project', async () => {
    current = view({
      settings: settings({
        level: 'act',
        consent: 'relaxed',
        sites: 'ask',
        screenshot: true,
        allowlist: [
          { site: 'https://a.example.com', build_urls: true, trusted: false },
          { site: 'https://b.example.com', build_urls: true, trusted: false },
        ],
      }),
    });
    await render();
    const parts = Array.from(el('browser-summary')?.children ?? []).map((c) =>
      c.textContent?.trim()
    );
    expect(parts).toEqual([
      'In this project the agent can',
      'Browse and act',
      'asks: Relaxed',
      '2 sites',
      'asks about new sites',
      'screenshots',
    ]);
    expect(el('browser-summary-reason')).toBeNull();
  });

  it('sums up the effective level and why it is lower than the saved one', async () => {
    const cases: Array<[Partial<BrowserSettingsView>, string, string]> = [
      [{ read_only: 'organization', effective_level: 'view' }, 'View only', 'read-only set by your organization'],
      [{ read_only: 'project', effective_level: 'view' }, 'View only', 'project read-only mode'],
      [{ read_only: 'integration', effective_level: 'view' }, 'View only', 'Always read-only'],
      [
        {
          effective_level: 'view',
          organization: { max_level: 'view', relaxed: true, trusted_sites: true, sensitive_pages: [] },
        },
        'View only',
        'capped by your organization',
      ],
    ];
    for (const [overrides, level, reason] of cases) {
      fixture.destroy();
      current = view({ settings: settings({ level: 'browse', sites: 'list' }), ...overrides });
      fixture = TestBed.createComponent(BrowserSettingsComponent);
      await render();
      expect(el('browser-summary-level')?.textContent?.trim()).toBe(level);
      expect(el('browser-summary-reason')?.textContent?.trim()).toBe(reason);
      expect(el('browser-summary')?.textContent).toContain('listed sites only');
    }
  });

  it('sums up Browse while the extension cannot act yet', async () => {
    current = view({ settings: settings({ level: 'act' }), act_available: false });
    await render();
    expect(el('browser-summary-level')?.textContent?.trim()).toBe('Browse');
    expect(el('browser-summary-reason')?.textContent?.trim()).toBe(
      'the Speedwave extension needs an update to act'
    );
    expect(el('browser-summary')?.textContent).not.toContain('asks:');
  });

  it('saves the chosen level for its project', async () => {
    await render();
    await check('browser-level-browse');
    expect(calls).toContainEqual({
      cmd: 'set_browser_settings',
      args: { project: 'demo', settings: settings({ level: 'browse' }) },
    });
    expect((el('browser-level-browse') as HTMLInputElement).checked).toBe(true);
  });

  it('locks the levels while the integration is always read-only and keeps the saved one', async () => {
    current = view({
      settings: settings({ level: 'act' }),
      effective_level: 'view',
      read_only: 'integration',
    });
    await render();
    const field = el('browser-level') as HTMLFieldSetElement;
    expect(field.disabled).toBe(true);
    expect(field.classList).toContain('locked');
    expect(el('browser-level-status')?.textContent?.replace(/\s+/g, ' ').trim()).toBe(
      'Read-only is on (for this integration). Your saved level, Browse and act, applies again when you turn it off.'
    );
    expect(el('browser-level-settings-link')).toBeNull();
    expect((el('browser-level-act') as HTMLInputElement).checked).toBe(true);
    expect(el('browser-level-act-state')?.textContent?.trim()).toBe('saved');
    expect(el('browser-level-view-state')?.textContent?.trim()).toBe('on');
    expect(el('browser-consent')).toBeNull();
    expect(
      el('browser-level-status')!.compareDocumentPosition(field) & Node.DOCUMENT_POSITION_FOLLOWING
    ).toBeTruthy();
  });

  it('says when read-only mode of the project locks the levels and links to the switch', async () => {
    current = view({
      settings: settings({ level: 'browse' }),
      effective_level: 'view',
      read_only: 'project',
    });
    await render();
    expect(el('browser-level-status')?.textContent?.replace(/\s+/g, ' ').trim()).toBe(
      'Read-only is on (for this project). Your saved level, Browse, applies again when you turn it off.'
    );
    const link = el('browser-level-settings-link') as HTMLAnchorElement;
    expect(link.textContent?.trim()).toBe('for this project');
    expect(link.getAttribute('href')).toBe('/settings#section-access');
    const navigate = vi.spyOn(TestBed.inject(Router), 'navigate').mockResolvedValue(true);
    link.click();
    expect(navigate).toHaveBeenCalledWith(['/settings'], { fragment: 'section-access' });
  });

  it('says when the organization locks the levels', async () => {
    current = view({
      settings: settings({ level: 'browse' }),
      effective_level: 'view',
      read_only: 'organization',
    });
    await render();
    expect(el('browser-level-status')?.textContent?.replace(/\s+/g, ' ').trim()).toBe(
      'Read-only is on (set by your organization). Your saved level, Browse, applies again when you turn it off.'
    );
    expect(el('browser-level-settings-link')).toBeNull();
  });

  it('reloads the settings after the always read-only switch is saved', async () => {
    await render();
    await settle();
    const before = calls.filter((c) => c.cmd === 'browser_settings').length;
    await check('integration-access-always');
    await settle();
    expect(calls.filter((c) => c.cmd === 'browser_settings').length).toBe(before + 1);
  });

  it('disables the levels above the organization limit and says so in their cards', async () => {
    current = view({
      settings: settings({ level: 'browse' }),
      effective_level: 'view',
      organization: { max_level: 'view', relaxed: true, trusted_sites: true, sensitive_pages: [] },
    });
    await render();
    expect((el('browser-level-browse') as HTMLInputElement).disabled).toBe(true);
    expect((el('browser-level-view') as HTMLInputElement).disabled).toBe(false);
    const foot = el('browser-level-browse-card')?.querySelector('[data-testid="browser-level-org"]');
    expect(foot?.textContent?.trim()).toBe('Your organization allows at most View only.');
    expect(el('browser-level-view-card')?.querySelector('[data-testid="browser-level-org"]')).toBeNull();
    expect(el('browser-level-browse-state')?.textContent?.trim()).toBe('saved');
  });

  it('has no organization line when the organization allows every offered level', async () => {
    current = view({
      organization: {
        max_level: 'act',
        relaxed: true,
        trusted_sites: true,
        sensitive_pages: [],
      },
    });
    await render();
    expect((el('browser-level-browse') as HTMLInputElement).disabled).toBe(false);
    expect(el('browser-level-org')).toBeNull();
  });

  it('shows the always read-only switch of the browser integration', async () => {
    await render();
    await settle();
    expect(calls).toContainEqual({
      cmd: 'get_integration_access',
      args: { project: 'demo', service: 'browser' },
    });
    expect(el('integration-access-help')?.textContent).toContain(
      'Read-only limits the agent to reading the tabs you add to the Speedwave tab group.'
    );
  });

  it('lists what the levels do not cover, word for word', async () => {
    await render();
    const field = el('browser-not-covered') as HTMLDetailsElement;
    expect(field.tagName).toBe('DETAILS');
    expect(field.open).toBe(false);
    expect(field.querySelector('summary')?.textContent?.trim()).toBe(
      'What these levels do not cover'
    );
    const items = Array.from(field.querySelectorAll('li')).map((li) =>
      li.textContent?.replace(/\s+/g, ' ').trim()
    );
    expect(items).toEqual(NOT_COVERED);
    expect(el('browser-not-covered-closing')?.textContent?.replace(/\s+/g, ' ').trim()).toBe(
      NOT_COVERED_CLOSING
    );
  });

  it('switches the sites mode and explains the ask mode', async () => {
    await render();
    expect(el('browser-sites')?.textContent).toContain('Sites:');
    expect(el('browser-sites')?.textContent).toContain('Only sites on the list');
    expect(el('browser-sites')?.textContent).toContain('Ask about new sites');
    expect(el('browser-sites-ask-help')).toBeNull();
    await check('browser-sites-ask');
    expect(saved()).toEqual([settings({ sites: 'ask' })]);
    expect(el('browser-sites-ask-help')?.textContent?.trim()).toBe(
      'You approve each new site when the agent first needs it. Read the site name before you approve.'
    );
  });

  it('adds, changes and removes allowlist rules', async () => {
    await render();
    const input = el('browser-site-input') as HTMLInputElement;
    input.value = 'https://example.com';
    input.dispatchEvent(new Event('input'));
    fixture.detectChanges();
    (el('browser-site-add') as HTMLButtonElement).click();
    await settle();
    expect(saved().at(-1)).toEqual(
      settings({ allowlist: [{ site: 'https://example.com', build_urls: true, trusted: false }] })
    );
    expect(el('browser-site-row-https://example.com')?.textContent).toContain(
      'Agent can type addresses'
    );
    expect(el('browser-site-row-https://example.com')?.textContent).toContain(
      'The agent can send any text to this site in the page address.'
    );
    expect((el('browser-site-input') as HTMLInputElement).value).toBe('');

    await check('browser-site-build-urls-https://example.com', false);
    expect(saved().at(-1)).toEqual(
      settings({ allowlist: [{ site: 'https://example.com', build_urls: false, trusted: false }] })
    );

    (el('browser-site-remove-https://example.com') as HTMLButtonElement).click();
    await settle();
    expect(saved().at(-1)).toEqual(settings());
    expect(el('browser-site-row-https://example.com')).toBeNull();
  });

  it('says which origin it saved for a pasted address and that the path is not saved', async () => {
    await render();
    shorten = {
      from: 'https://www.r-gol.com/buty?x=1#a',
      to: { site: 'https://www.r-gol.com', path_dropped: true },
    };
    const input = el('browser-site-input') as HTMLInputElement;
    input.value = 'https://www.r-gol.com/buty?x=1#a';
    input.dispatchEvent(new Event('input'));
    fixture.detectChanges();
    (el('browser-site-add') as HTMLButtonElement).click();
    await settle();
    expect(saved().at(-1)?.allowlist).toEqual([
      { site: 'https://www.r-gol.com/buty?x=1#a', build_urls: true, trusted: false },
    ]);
    expect(el('browser-site-row-https://www.r-gol.com')).not.toBeNull();
    expect(el('browser-site-saved-as')?.textContent?.replace(/\s+/g, ' ').trim()).toBe(
      'Saved as https://www.r-gol.com. Sites are saved without a path, so the agent can open any page of this site.'
    );

    await check('browser-site-build-urls-https://www.r-gol.com', false);
    expect(el('browser-site-saved-as')).toBeNull();
  });

  it('says which origin it saved for an address with only a trailing slash', async () => {
    await render();
    shorten = {
      from: 'https://www.r-gol.com/',
      to: { site: 'https://www.r-gol.com', path_dropped: false },
    };
    const input = el('browser-site-input') as HTMLInputElement;
    input.value = 'https://www.r-gol.com/';
    input.dispatchEvent(new Event('input'));
    fixture.detectChanges();
    (el('browser-site-add') as HTMLButtonElement).click();
    await settle();
    expect(el('browser-site-saved-as')?.textContent?.trim()).toBe(
      'Saved as https://www.r-gol.com.'
    );
  });

  it('adds a wildcard without built addresses', async () => {
    await render();
    const input = el('browser-site-input') as HTMLInputElement;
    input.value = '  *.example.com ';
    input.dispatchEvent(new Event('input'));
    fixture.detectChanges();
    (el('browser-site-add') as HTMLButtonElement).click();
    await settle();
    expect(saved().at(-1)).toEqual(
      settings({ allowlist: [{ site: '*.example.com', build_urls: false, trusted: false }] })
    );
  });

  it('lets the agent build addresses only for an exact site', async () => {
    current = view({
      settings: settings({
        allowlist: [
          { site: '*.example.com', build_urls: false, trusted: false },
          { site: 'https://jira.example.com', build_urls: false, trusted: false },
        ],
      }),
    });
    await render();
    const wildcard = el('browser-site-build-urls-*.example.com') as HTMLInputElement;
    expect(wildcard.disabled).toBe(true);
    expect(el('browser-site-row-*.example.com')?.textContent).toContain(
      'Only for an exact site address.'
    );
    expect(el('browser-site-row-*.example.com')?.textContent).not.toContain(
      'The agent can send any text to this site in the page address.'
    );
    const exact = el('browser-site-build-urls-https://jira.example.com') as HTMLInputElement;
    expect(exact.disabled).toBe(false);
    expect(el('browser-site-row-https://jira.example.com')?.textContent).not.toContain(
      'Only for an exact site address.'
    );
  });

  it('lets a stored wildcard flag be turned off but not on', async () => {
    current = view({
      settings: settings({
        allowlist: [{ site: '*.example.com', build_urls: true, trusted: false }],
      }),
    });
    await render();
    const wildcard = el('browser-site-build-urls-*.example.com') as HTMLInputElement;
    expect(wildcard.checked).toBe(true);
    expect(wildcard.disabled).toBe(false);
    expect(el('browser-site-row-*.example.com')?.textContent).toContain(
      'Only for an exact site address.'
    );

    await check('browser-site-build-urls-*.example.com', false);
    expect(saved().at(-1)).toEqual(
      settings({ allowlist: [{ site: '*.example.com', build_urls: false, trusted: false }] })
    );
    expect((el('browser-site-build-urls-*.example.com') as HTMLInputElement).disabled).toBe(true);

    const before = saved().length;
    await check('browser-site-build-urls-*.example.com', true);
    expect(saved().length).toBe(before);
  });

  it('shows the error of an invalid rule and keeps the stored settings', async () => {
    await render();
    saveError = 'Invalid site "example.com": use https://host or *.domain.';
    const input = el('browser-site-input') as HTMLInputElement;
    input.value = 'example.com';
    input.dispatchEvent(new Event('input'));
    input.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter' }));
    await settle();
    expect(el('browser-settings-error')?.textContent).toContain('Invalid site "example.com"');
    expect(el('browser-site-row-example.com')).toBeNull();
    expect((el('browser-site-input') as HTMLInputElement).value).toBe('example.com');
  });

  it('saves the screenshot switch', async () => {
    await render();
    expect(el('browser-screenshot-row')?.textContent).toContain(
      'Let the agent take screenshots of added tabs'
    );
    await check('browser-screenshot');
    expect(saved()).toEqual([settings({ screenshot: true })]);
  });

  it('shows the screenshot switch off and disabled under a PII policy', async () => {
    current = view({ settings: settings({ screenshot: false }), pii_policy_active: true });
    await render();
    const toggle = el('browser-screenshot') as HTMLInputElement;
    expect(toggle.checked).toBe(false);
    expect(toggle.disabled).toBe(true);
    expect(el('browser-screenshot-pii')?.textContent?.replace(/\s+/g, ' ').trim()).toBe(
      "Screenshots are off while this project's PII policy is on. Change it in Security settings."
    );
    const link = el('browser-screenshot-pii-link') as HTMLAnchorElement;
    expect(link.getAttribute('href')).toBe('/settings#section-security');
  });

  it('has no screenshot PII line without a PII policy', async () => {
    await render();
    expect(el('browser-screenshot-pii')).toBeNull();
  });

  it('offers acting only to an extension that announced it', async () => {
    current = view({ act_available: false });
    await render();
    expect((el('browser-level-act') as HTMLInputElement).disabled).toBe(true);
    const update = el('browser-level-act-card')?.querySelector(
      '[data-testid="browser-level-update"]'
    );
    expect(update?.textContent?.trim()).toBe('Update the Speedwave extension to let the agent act.');
    fixture.destroy();
    current = view({ act_available: false, settings: settings({ level: 'act' }) });
    fixture = TestBed.createComponent(BrowserSettingsComponent);
    await render();
    expect((el('browser-level-act') as HTMLInputElement).disabled).toBe(false);
  });

  it('asks inside the act card before it turns acting on and saves the chosen consent mode', async () => {
    current = view({ settings: settings({ level: 'browse' }) });
    await render();
    await check('browser-level-act');
    expect(saved()).toEqual([]);
    const card = el('browser-level-act-card') as HTMLElement;
    const prompt = card.querySelector('[data-testid="browser-act-prompt"]');
    expect(prompt).not.toBeNull();
    const text = prompt?.textContent?.replace(/\s+/g, ' ') ?? '';
    for (const part of [
      'Confirm to let the agent act as you',
      'It clicks, types, submits forms and uploads project files on the allowed sites, signed in as you.',
      'Before it acts, it asks you in the Speedwave panel in Chrome.',
      'Signing in, one-time codes, payments, CAPTCHAs and granting access always stay with you.',
      'Ask before acting',
      'Careful · recommended',
      'Relaxed',
      'Asks before the first action on each site in a task, ordinary clicks included. Deleting always asks.',
      'Turn on Browse and act',
      'Keep Browse',
    ]) {
      expect(text).toContain(part);
    }
    expect(text).not.toMatch(FORBIDDEN_WORDS);
    expect((el('browser-act-consent-careful') as HTMLInputElement).checked).toBe(true);
    expect(el('browser-level-act-state')?.textContent?.trim()).toBe('not on yet');
    expect(el('browser-level-browse-state')?.textContent?.trim()).toBe('on');
    await check('browser-act-consent-relaxed');
    expect(prompt?.textContent).toContain(
      'Asks only before typing, submitting, deleting and uploading. Other clicks run without asking.'
    );
    (el('browser-act-turn-on') as HTMLButtonElement).click();
    await settle();
    expect(saved()).toEqual([settings({ level: 'act', consent: 'relaxed' })]);
    expect(el('browser-act-prompt')).toBeNull();
    const after = el('browser-level-act-card') as HTMLElement;
    expect(after.querySelector('[data-testid="browser-consent"]')).not.toBeNull();
    expect(after.querySelector('[data-testid="browser-show-actions-row"]')).not.toBeNull();
    expect((el('browser-level-act') as HTMLInputElement).checked).toBe(true);
    expect(el('browser-level-act-state')?.textContent?.trim()).toBe('on');
  });

  it('starts the act prompt on Careful even when Relaxed is saved', async () => {
    current = view({ settings: settings({ level: 'browse', consent: 'relaxed' }) });
    await render();
    await check('browser-level-act');
    expect((el('browser-act-consent-careful') as HTMLInputElement).checked).toBe(true);
  });

  it('keeps the level when the person keeps the previous level', async () => {
    current = view({ settings: settings({ level: 'browse' }) });
    await render();
    await check('browser-level-act');
    (el('browser-act-cancel') as HTMLButtonElement).click();
    await settle();
    expect(saved()).toEqual([]);
    expect(el('browser-act-prompt')).toBeNull();
    expect((el('browser-level-browse') as HTMLInputElement).checked).toBe(true);
    expect((el('browser-level-act') as HTMLInputElement).checked).toBe(false);
  });

  it('changes the consent mode and show actions in the act card without changing the level', async () => {
    current = view({ settings: settings({ level: 'act' }) });
    await render();
    const card = el('browser-level-act-card') as HTMLElement;
    expect(card.querySelector('[data-testid="browser-consent"]')?.textContent).toContain(
      'Careful · recommended'
    );
    await check('browser-consent-relaxed');
    expect(saved().at(-1)).toEqual(settings({ level: 'act', consent: 'relaxed' }));
    await check('browser-show-actions', false);
    expect(saved().at(-1)).toEqual(
      settings({ level: 'act', consent: 'relaxed', show_actions: false })
    );
    expect(el('browser-show-actions-row')?.textContent?.replace(/\s+/g, ' ')).toContain(
      'Brings the tab to the front and marks the element before each action. Off: the agent works in background tabs.'
    );
    expect(el('browser-consent')?.closest('[data-testid="browser-level-act-card"]')).not.toBeNull();
  });

  it('shows the organization locks of relaxed, trusted sites and sensitive pages', async () => {
    current = view({
      settings: settings({
        level: 'act',
        allowlist: [{ site: 'https://jira.example.com', build_urls: false, trusted: false }],
      }),
      organization: {
        max_level: 'act',
        relaxed: false,
        trusted_sites: false,
        sensitive_pages: ['*.bank.example/admin/*'],
      },
      locks: { relaxed: true, trusted_sites: ['https://jira.example.com'] },
    });
    await render();
    expect((el('browser-consent-relaxed') as HTMLInputElement).disabled).toBe(true);
    expect(el('browser-consent-org')?.textContent?.trim()).toBe(
      'Your organization allows only Careful.'
    );
    expect((el('browser-site-trusted-https://jira.example.com') as HTMLInputElement).disabled).toBe(
      true
    );
    expect(el('browser-trusted-org')?.textContent?.trim()).toBe(
      'Your organization does not allow sites where the agent acts without asking.'
    );
    expect(el('browser-sensitive-org-*.bank.example/admin/*')?.textContent).toContain(
      'Set by your organization'
    );
    expect(el('browser-sensitive-remove-*.bank.example/admin/*')).toBeNull();
  });

  it('adds and removes sensitive pages', async () => {
    await render();
    expect(el('browser-sensitive-pages')?.textContent?.replace(/\s+/g, ' ')).toContain(
      'The agent does not read these pages and hands every action on them to you. Use patterns such as gitlab.example.com/-/user_settings/*.'
    );
    const input = el('browser-sensitive-input') as HTMLInputElement;
    input.value = 'gitlab.example.com/-/user_settings/*';
    input.dispatchEvent(new Event('input'));
    await settle();
    (el('browser-sensitive-add') as HTMLButtonElement).click();
    await settle();
    expect(saved().at(-1)?.sensitive_pages).toEqual(['gitlab.example.com/-/user_settings/*']);
    expect(input.value).toBe('');
    (
      el('browser-sensitive-remove-gitlab.example.com/-/user_settings/*') as HTMLButtonElement
    ).click();
    await settle();
    expect(saved().at(-1)?.sensitive_pages).toEqual([]);
  });

  it('uses no word that promises protection', async () => {
    current = view({ settings: settings({ level: 'act' }) });
    await render();
    const field = el('browser-not-covered') as HTMLDetailsElement;
    expect(fixture.nativeElement.textContent.replace(field.textContent ?? '', '')).not.toMatch(
      FORBIDDEN_WORDS
    );
  });
});

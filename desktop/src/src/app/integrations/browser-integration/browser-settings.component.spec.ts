import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest';
import { ComponentFixture, TestBed } from '@angular/core/testing';
import { provideRouter, Router } from '@angular/router';
import { BrowserSettingsComponent } from './browser-settings.component';
import { TauriService } from '../../services/tauri.service';
import { ProjectStateService } from '../../services/project-state.service';
import { MockTauriService } from '../../testing/mock-tauri.service';
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { findSrcRoot } from '../../testing/src-root';
import type {
  BrowserSettings,
  BrowserSettingsView,
  BrowserShortenedSite,
  BrowserSiteRule,
} from '../../models/browser';

const NOT_COVERED = [
  'A page can contain text written to mislead the agent.',
  'What the agent reads becomes part of the conversation with the model. Other tools (web fetch, commands, other integrations) can send it elsewhere. No browser level blocks that.',
  'Password fields and saved passwords are hidden from the agent, and text that looks like a token or key is masked. Other text on the page is not.',
  "Speedwave's extension, not the browser, keeps the agent inside the Speedwave tab group.",
  'A page can open new tabs or move to another site on its own. The agent stops reading a tab when it leaves the sites you allowed.',
  'Another extension, such as a password manager, can pause the agent on a page.',
  'With Browse and act, a page can lead the agent to click or type something you did not ask for. Your approval is the check; on Relaxed and on sites where the agent acts without asking, some actions run without it.',
  'The agent recognises buttons that create tokens, keys or invitations by their labels. A button without such a label counts as an ordinary click.',
  'A page can show a token or key in a format Speedwave does not recognise. The agent could use it outside the browser.',
  'An approval for a site until the end of a task also covers other conversations of this project during that time.',
  'With "Show what the agent does" off, the agent acts in tabs you are not looking at.',
  'An Office Script the agent runs can change the whole workbook and send its data to the internet. On Relaxed and on sites where the agent acts without asking, it can run one without your approval.',
  'On a site where the agent works from screenshots, text in the picture can mislead the agent like text on a page.',
  'A screenshot also shows confidential data visible on the page. It goes to the model as a picture, without the masking of tokens and keys.',
  'A site that works from screenshots can redraw its canvas between your approval and the click. Speedwave cannot detect that, so the click lands on what is drawn then.',
  'After an approval until the end of the task, a point the agent misjudges on a site that works from screenshots clicks another cell without asking you.',
  'In a project without a PII policy, a sheet with personal data or secrets reaches the model as a picture.',
  'A password box that a site draws on its canvas is not hidden on the screenshot.',
  'On a site where the agent works from screenshots, form fields are visible on the picture. A secret in a shape Speedwave does not recognise, such as a database password in a plain text field, reaches the model.',
  'With "Show what the agent does" off, the agent also clicks and types on a site that works from screenshots in a tab you are not looking at, so you do not see the spot it clicks.',
];
const SCREEN_FACTS = [
  [
    'When to use it',
    'Only for apps drawn on a canvas: Excel Online, Google Sheets, graphic editors. Not to get around a page whose buttons and fields the agent can use.',
  ],
  [
    'Why Browse and act alone is better',
    'The agent acts on named elements Speedwave can judge: deleting, sending, paying and password fields ask you or wait for you. Page text goes through the secret filter, PII tokenization and the untrusted-content markers. It works with a PII policy and on wildcard sites, a click by reference survives scrolling, zoom and redraws, and text costs fewer tokens than a screenshot before every click.',
  ],
  [
    'Why it is riskier',
    'The picture skips PII tokenization and the secret filter. A click at a point has no element Speedwave can judge. Form fields on this site are visible, except the ones below.',
  ],
  ['What it captures', 'The page you see in one tab. Not other tabs, apps or your desktop.'],
  ['When', 'When the agent asks for one. It does not record the tab.'],
  [
    'What is hidden',
    'Password, one-time code, address and card fields, fields holding something shaped like a token or key, and parts from sites you have not allowed are black. Other form fields and the rest are visible, confidential data too.',
  ],
  ['Where it goes', 'To the AI model, as part of the conversation.'],
  [
    'Before it clicks',
    "You see the spot on a crop and allow the click, once or for the task. The agent can't tell what a button does.",
  ],
];
const EXCEL = 'https://euc-excel.officeapps.live.com';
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
    organization: {
      max_level: 'act',
      relaxed: true,
      trusted_sites: true,
      sensitive_pages: [],
      work_from_screenshots: true,
    },
    locks: { relaxed: false, trusted_sites: [], work_from_screenshots: [] },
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
  let tauri: MockTauriService;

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
    tauri = new MockTauriService();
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
          {
            site: 'https://a.example.com',
            build_urls: true,
            trusted: false,
            work_from_screenshots: false,
          },
          {
            site: 'https://b.example.com',
            build_urls: true,
            trusted: false,
            work_from_screenshots: false,
          },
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
      [
        { read_only: 'organization', effective_level: 'view' },
        'View only',
        'read-only set by your organization',
      ],
      [{ read_only: 'project', effective_level: 'view' }, 'View only', 'project read-only mode'],
      [{ read_only: 'integration', effective_level: 'view' }, 'View only', 'Always read-only'],
      [
        {
          effective_level: 'view',
          organization: {
            max_level: 'view',
            relaxed: true,
            trusted_sites: true,
            sensitive_pages: [],
            work_from_screenshots: true,
          },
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
    current = view({
      settings: settings({ level: 'act' }),
      effective_level: 'browse',
      act_available: false,
    });
    await render();
    expect(el('browser-summary-level')?.textContent?.trim()).toBe('Browse');
    expect(el('browser-level-browse-state')?.textContent?.trim()).toBe('on');
    expect(el('browser-level-act-state')?.textContent?.trim()).toBe('saved');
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
      organization: {
        max_level: 'view',
        relaxed: true,
        trusted_sites: true,
        sensitive_pages: [],
        work_from_screenshots: true,
      },
    });
    await render();
    expect((el('browser-level-browse') as HTMLInputElement).disabled).toBe(true);
    expect((el('browser-level-view') as HTMLInputElement).disabled).toBe(false);
    const foot = el('browser-level-browse-card')?.querySelector(
      '[data-testid="browser-level-org"]'
    );
    expect(foot?.textContent?.trim()).toBe('Your organization allows at most View only.');
    expect(
      el('browser-level-view-card')?.querySelector('[data-testid="browser-level-org"]')
    ).toBeNull();
    expect(el('browser-level-browse-state')?.textContent?.trim()).toBe('saved');
  });

  it('has no organization line when the organization allows every offered level', async () => {
    current = view({
      organization: {
        max_level: 'act',
        relaxed: true,
        trusted_sites: true,
        sensitive_pages: [],
        work_from_screenshots: true,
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

  it('lists what the settings do not protect against, word for word', async () => {
    await render();
    const field = el('browser-not-covered') as HTMLDetailsElement;
    expect(field.tagName).toBe('DETAILS');
    expect(field.open).toBe(false);
    expect(field.querySelector('summary')?.textContent?.replace(/\s+/g, ' ').trim()).toBe(
      `What these settings do not protect against ${NOT_COVERED.length}`
    );
    expect(el('browser-not-covered-count')?.textContent?.trim()).toBe(`${NOT_COVERED.length}`);
    const items = Array.from(field.querySelectorAll('li')).map((li) =>
      li.textContent?.replace(/\s+/g, ' ').trim()
    );
    expect(items).toEqual(NOT_COVERED);
    expect(el('browser-not-covered-closing')?.textContent?.replace(/\s+/g, ' ').trim()).toBe(
      NOT_COVERED_CLOSING
    );
  });

  it('shows the sites only at a level that opens pages', async () => {
    await render();
    expect(el('browser-sites')).toBeNull();
    await check('browser-level-browse');
    expect(el('browser-sites')).not.toBeNull();
  });

  it('shows the sites while acting waits for its confirmation', async () => {
    await render();
    await check('browser-level-act');
    expect(el('browser-act-prompt')).not.toBeNull();
    expect(el('browser-sites')).not.toBeNull();
  });

  it('switches the sites mode and explains both modes', async () => {
    current = view({ settings: settings({ level: 'browse' }) });
    await render();
    const mode = el('browser-sites-mode')?.textContent ?? '';
    expect(mode).toContain('New sites');
    expect(mode).toContain('Only listed sites');
    expect(mode).toContain('Ask about new sites');
    expect(el('browser-sites-list-help')?.textContent?.trim()).toBe(
      'The agent works only on the sites below. Nothing new is asked.'
    );
    expect(el('browser-sites-ask-help')).toBeNull();
    await check('browser-sites-ask');
    expect(saved()).toEqual([settings({ level: 'browse', sites: 'ask' })]);
    expect(el('browser-sites-ask-help')?.textContent?.replace(/\s+/g, ' ').trim()).toBe(
      'When the agent needs a site not on the list, it asks you in the Speedwave panel in your browser. Approving adds the site here.'
    );
  });

  it('explains the switch columns once, in a legend above the table', async () => {
    current = view({
      settings: settings({
        level: 'act',
        allowlist: [
          {
            site: 'https://a.example.com',
            build_urls: true,
            trusted: false,
            work_from_screenshots: false,
          },
          {
            site: 'https://b.example.com',
            build_urls: true,
            trusted: false,
            work_from_screenshots: false,
          },
        ],
      }),
    });
    await render();
    const legend = el('browser-sites-legend') as HTMLElement;
    expect(legend.tagName).toBe('DL');
    const text = legend.textContent?.replace(/\s+/g, ' ') ?? '';
    expect(text).toContain(
      'Types addresses The agent may type any address on this site, so text from the conversation can end up in a URL. Off: it only follows links found on pages.'
    );
    expect(text).toContain(
      'Acts without asking Typing, clicking and submitting on this site run without your approval. Deleting still asks. Text on the site can steer the agent.'
    );
    expect(text).not.toMatch(FORBIDDEN_WORDS);
    expect(
      legend.compareDocumentPosition(el('browser-sites-table')!) & Node.DOCUMENT_POSITION_FOLLOWING
    ).toBeTruthy();
    const row = el('browser-site-row-https://a.example.com')?.textContent ?? '';
    expect(row).not.toContain('Types addresses');
    expect(row.trim()).toContain('a.example.com');
  });

  it('has no column for acting without asking below the act level', async () => {
    current = view({
      settings: settings({
        level: 'browse',
        allowlist: [
          {
            site: 'https://a.example.com',
            build_urls: true,
            trusted: false,
            work_from_screenshots: false,
          },
        ],
      }),
    });
    await render();
    expect(el('browser-sites-legend')?.textContent).not.toContain('Acts without asking');
    expect(el('browser-sites-table')?.querySelectorAll('th').length).toBe(3);
    expect(el('browser-site-trusted-https://a.example.com')).toBeNull();
  });

  it('carries a label next to every site switch for the narrow layout', async () => {
    current = view({
      settings: settings({
        level: 'act',
        allowlist: [
          {
            site: 'https://gitlab.example.com',
            build_urls: true,
            trusted: false,
            work_from_screenshots: false,
          },
        ],
      }),
    });
    await render();
    const labelOf = (id: string): string | null | undefined =>
      el(id)?.closest('td.browser-toggle-cell')?.getAttribute('data-label');
    expect(labelOf('browser-site-build-urls-https://gitlab.example.com')).toBe('Types addresses');
    expect(labelOf('browser-site-trusted-https://gitlab.example.com')).toBe('Acts without asking');
    expect(el('browser-sites-mode')?.classList).toContain('browser-sites-mode');
    expect(el('browser-sites-mode')?.classList).not.toContain('items-center');
  });

  it('keeps the site table free of a horizontal scrollbar, with switches centred in their row', async () => {
    current = view({
      settings: settings({
        level: 'act',
        allowlist: [
          {
            site: 'https://gitlab.example.com',
            build_urls: true,
            trusted: false,
            work_from_screenshots: false,
          },
        ],
      }),
    });
    await render();
    for (const id of [
      'browser-site-build-urls-https://gitlab.example.com',
      'browser-site-trusted-https://gitlab.example.com',
    ]) {
      expect(el(id)?.closest('.browser-cell')?.parentElement?.tagName).toBe('TD');
    }
    const css = readFileSync(join(findSrcRoot(), 'styles.css'), 'utf-8');
    const block = (selector: string): string => {
      const at = css.indexOf(`  ${selector} {`);
      expect(at, selector).toBeGreaterThan(-1);
      return css.slice(at, css.indexOf('}', at));
    };
    expect(block('.browser-table-wrap')).toContain('overflow-x: hidden');
    expect(block('.browser-table-wrap.scroll')).toContain('max-height: 560px');
    expect(block('.browser-sites-table')).toContain('table-layout: fixed');
    expect(block('.browser-cell')).toContain('align-items: center');
  });

  it('stacks the site rows and the New sites buttons up to 640 px without sideways scrolling', () => {
    const css = readFileSync(join(findSrcRoot(), 'styles.css'), 'utf-8');
    const start = css.indexOf('@media (max-width: 640px)');
    expect(start).toBeGreaterThan(-1);
    const narrow = css.slice(start, css.indexOf('\n  }\n}', start));
    const rule = (selector: string): string => {
      const at = narrow.indexOf(`${selector} {`);
      expect(at, selector).toBeGreaterThan(-1);
      return narrow.slice(at, narrow.indexOf('}', at));
    };
    expect(rule('.browser-sites-mode')).toContain('flex-direction: column');
    expect(rule('.browser-sites-mode')).toContain('align-items: flex-start');
    expect(rule('.browser-table-wrap')).toContain('overflow-x: hidden');
    expect(rule('.browser-sites-table tbody tr')).toContain('display: grid');
    expect(rule('.browser-sites-table td.browser-toggle-cell')).toContain('grid-column: 1 / -1');
    expect(rule('.browser-sites-table td.browser-toggle-cell::before')).toContain(
      'content: attr(data-label)'
    );
    expect(css.slice(0, start)).not.toContain('attr(data-label)');
    expect(css).toMatch(/\.browser-segmented span \{[^}]*white-space: nowrap;/);
  });

  it('names the site in the label of every switch and of the remove button', async () => {
    current = view({
      settings: settings({
        level: 'act',
        allowlist: [
          {
            site: 'https://gitlab.example.com',
            build_urls: true,
            trusted: false,
            work_from_screenshots: false,
          },
        ],
      }),
    });
    await render();
    expect(
      el('browser-site-build-urls-https://gitlab.example.com')?.getAttribute('aria-label')
    ).toBe('Types addresses on https://gitlab.example.com');
    expect(el('browser-site-trusted-https://gitlab.example.com')?.getAttribute('aria-label')).toBe(
      'Acts without asking on https://gitlab.example.com'
    );
    const remove = el('browser-site-remove-https://gitlab.example.com') as HTMLButtonElement;
    expect(remove.getAttribute('aria-label')).toBe('Remove https://gitlab.example.com');
    expect(remove.textContent?.trim()).toBe('');
    expect(remove.querySelector('svg')).not.toBeNull();
  });

  it('adds and changes allowlist rules', async () => {
    current = view({ settings: settings({ level: 'browse' }) });
    await render();
    const input = el('browser-site-input') as HTMLInputElement;
    input.value = 'https://example.com';
    input.dispatchEvent(new Event('input'));
    fixture.detectChanges();
    expect(el('browser-site-add')?.textContent?.trim()).toBe('Add site');
    (el('browser-site-add') as HTMLButtonElement).click();
    await settle();
    expect(saved().at(-1)).toEqual(
      settings({
        level: 'browse',
        allowlist: [
          {
            site: 'https://example.com',
            build_urls: true,
            trusted: false,
          },
        ],
      })
    );
    expect(el('browser-site-row-https://example.com')).not.toBeNull();
    expect((el('browser-site-input') as HTMLInputElement).value).toBe('');

    await check('browser-site-build-urls-https://example.com', false);
    expect(saved().at(-1)).toEqual(
      settings({
        level: 'browse',
        allowlist: [
          {
            site: 'https://example.com',
            build_urls: false,
            trusted: false,
          },
        ],
      })
    );
  });

  it('removes a rule at once and puts it back with its flags on Undo', async () => {
    const rules = [
      {
        site: 'https://a.example.com',
        build_urls: true,
        trusted: false,
        work_from_screenshots: false,
      },
      {
        site: 'https://b.example.com',
        build_urls: false,
        trusted: true,
        work_from_screenshots: false,
      },
      {
        site: 'https://c.example.com',
        build_urls: true,
        trusted: false,
        work_from_screenshots: false,
      },
    ];
    current = view({ settings: settings({ level: 'act', allowlist: rules }) });
    await render();
    (el('browser-site-remove-https://b.example.com') as HTMLButtonElement).click();
    await settle();
    expect(saved().at(-1)?.allowlist).toEqual([rules[0], rules[2]]);
    expect(el('browser-site-row-https://b.example.com')).toBeNull();
    const removed = el('browser-site-removed') as HTMLElement;
    expect(removed.textContent?.replace(/\s+/g, ' ').trim()).toBe(
      'Removed https://b.example.com. Undo'
    );
    expect(removed.previousElementSibling?.getAttribute('data-testid')).toBe(
      'browser-site-row-https://a.example.com'
    );
    (el('browser-site-undo') as HTMLButtonElement).click();
    await settle();
    expect(saved().at(-1)?.allowlist).toEqual(rules);
    expect(el('browser-site-removed')).toBeNull();
    expect(el('browser-site-row-https://b.example.com')).not.toBeNull();
  });

  it('drops the Undo row after six seconds', async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    try {
      current = view({
        settings: settings({
          level: 'browse',
          allowlist: [
            {
              site: 'https://a.example.com',
              build_urls: true,
              trusted: false,
              work_from_screenshots: false,
            },
          ],
        }),
      });
      await render();
      (el('browser-site-remove-https://a.example.com') as HTMLButtonElement).click();
      await settle();
      expect(el('browser-site-removed')).not.toBeNull();
      vi.advanceTimersByTime(5900);
      fixture.detectChanges();
      expect(el('browser-site-removed')).not.toBeNull();
      vi.advanceTimersByTime(200);
      fixture.detectChanges();
      expect(el('browser-site-removed')).toBeNull();
    } finally {
      vi.useRealTimers();
    }
  });

  it('filters the sites when the list has more than eight', async () => {
    const sites = (n: number) =>
      Array.from({ length: n }, (_, i) => ({
        site: `https://site${i}.example.com`,
        build_urls: true,
        trusted: false,
        work_from_screenshots: false,
      }));
    current = view({ settings: settings({ level: 'browse', allowlist: sites(8) }) });
    await render();
    expect(el('browser-site-filter')).toBeNull();
    expect(el('browser-sites-table')?.closest('.scroll')).toBeNull();
    fixture.destroy();
    current = view({ settings: settings({ level: 'browse', allowlist: sites(9) }) });
    fixture = TestBed.createComponent(BrowserSettingsComponent);
    await render();
    const filter = el('browser-site-filter') as HTMLInputElement;
    expect(filter.getAttribute('aria-label')).toBe('Filter sites');
    filter.value = 'SITE3';
    filter.dispatchEvent(new Event('input'));
    fixture.detectChanges();
    expect(el('browser-site-row-https://site3.example.com')).not.toBeNull();
    expect(el('browser-site-row-https://site4.example.com')).toBeNull();
    filter.value = 'nothing';
    filter.dispatchEvent(new Event('input'));
    fixture.detectChanges();
    expect(el('browser-site-no-match')?.textContent?.trim()).toBe('No site matches "nothing".');
  });

  it('scrolls the table on its own only above twenty sites', async () => {
    const sites = (n: number) =>
      Array.from({ length: n }, (_, i) => ({
        site: `https://site${i}.example.com`,
        build_urls: true,
        trusted: false,
        work_from_screenshots: false,
      }));
    current = view({ settings: settings({ level: 'browse', allowlist: sites(20) }) });
    await render();
    expect(el('browser-sites-table')?.closest('.browser-table-wrap')?.classList).not.toContain(
      'scroll'
    );
    fixture.destroy();
    current = view({ settings: settings({ level: 'browse', allowlist: sites(21) }) });
    fixture = TestBed.createComponent(BrowserSettingsComponent);
    await render();
    expect(el('browser-sites-table')?.closest('.browser-table-wrap')?.classList).toContain(
      'scroll'
    );
  });

  it('puts the counter and the filter in one row under the add field, above the table', async () => {
    current = view({
      settings: settings({
        level: 'browse',
        allowlist: Array.from({ length: 9 }, (_, i) => ({
          site: `https://site${i}.example.com`,
          build_urls: true,
          trusted: false,
          work_from_screenshots: false,
        })),
      }),
    });
    await render();
    const head = el('browser-site-list-head') as HTMLElement;
    expect(head.contains(el('browser-site-filter'))).toBe(true);
    expect(head.contains(el('browser-site-count'))).toBe(true);
    expect(el('browser-site-add')?.parentElement?.contains(el('browser-site-filter'))).toBe(false);
    const follows = (a: Element | null, b: Element | null): boolean =>
      !!a && !!b && !!(a.compareDocumentPosition(b) & Node.DOCUMENT_POSITION_FOLLOWING);
    expect(follows(el('browser-site-input'), head)).toBe(true);
    expect(follows(head, el('browser-sites-table'))).toBe(true);
  });

  it('counts the sites against the limit and stops adding at the limit', async () => {
    current = view({
      settings: settings({
        level: 'browse',
        allowlist: [
          {
            site: 'https://a.example.com',
            build_urls: true,
            trusted: false,
            work_from_screenshots: false,
          },
        ],
      }),
    });
    await render();
    expect(el('browser-site-count')?.textContent?.trim()).toBe('1 of 100 sites');
    fixture.destroy();
    current = view({
      settings: settings({
        level: 'browse',
        allowlist: Array.from({ length: 100 }, (_, i) => ({
          site: `https://site${i}.example.com`,
          build_urls: true,
          trusted: false,
          work_from_screenshots: false,
        })),
      }),
    });
    fixture = TestBed.createComponent(BrowserSettingsComponent);
    await render();
    expect(el('browser-site-count')?.textContent?.trim()).toBe('100 of 100 sites');
    const input = el('browser-site-input') as HTMLInputElement;
    input.value = 'https://more.example.com';
    input.dispatchEvent(new Event('input'));
    fixture.detectChanges();
    expect((el('browser-site-add') as HTMLButtonElement).disabled).toBe(true);
  });

  it('says there are no sites yet', async () => {
    current = view({ settings: settings({ level: 'browse' }) });
    await render();
    expect(el('browser-sites-empty')?.textContent?.trim()).toBe('No sites yet.');
    expect(el('browser-sites-table')).toBeNull();
  });

  it('says which origin it saved for a pasted address and that the path is not saved', async () => {
    current = view({ settings: settings({ level: 'browse' }) });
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
      {
        site: 'https://www.r-gol.com/buty?x=1#a',
        build_urls: true,
        trusted: false,
      },
    ]);
    expect(el('browser-site-row-https://www.r-gol.com')).not.toBeNull();
    expect(el('browser-site-saved-as')?.textContent?.replace(/\s+/g, ' ').trim()).toBe(
      'Saved as https://www.r-gol.com. Sites are saved without a path, so the agent can open any page of this site.'
    );
    expect(
      el('browser-site-input')!.compareDocumentPosition(el('browser-site-saved-as')!) &
        Node.DOCUMENT_POSITION_FOLLOWING
    ).toBeTruthy();
    expect(
      el('browser-site-saved-as')!.compareDocumentPosition(el('browser-sites-table')!) &
        Node.DOCUMENT_POSITION_FOLLOWING
    ).toBeTruthy();

    await check('browser-site-build-urls-https://www.r-gol.com', false);
    expect(el('browser-site-saved-as')).toBeNull();
  });

  it('says which origin it saved for an address with only a trailing slash', async () => {
    current = view({ settings: settings({ level: 'browse' }) });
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
    current = view({ settings: settings({ level: 'browse' }) });
    await render();
    const input = el('browser-site-input') as HTMLInputElement;
    input.value = '  *.example.com ';
    input.dispatchEvent(new Event('input'));
    fixture.detectChanges();
    (el('browser-site-add') as HTMLButtonElement).click();
    await settle();
    expect(saved().at(-1)).toEqual(
      settings({
        level: 'browse',
        allowlist: [
          {
            site: '*.example.com',
            build_urls: false,
            trusted: false,
          },
        ],
      })
    );
    expect(el('browser-site-row-*.example.com')?.textContent).toContain('all subdomains');
  });

  it('lets the agent type addresses and act without asking only on an exact site', async () => {
    current = view({
      settings: settings({
        level: 'act',
        allowlist: [
          {
            site: '*.example.com',
            build_urls: false,
            trusted: false,
            work_from_screenshots: false,
          },
          {
            site: 'https://jira.example.com',
            build_urls: false,
            trusted: false,
            work_from_screenshots: false,
          },
        ],
      }),
      locks: { relaxed: false, trusted_sites: ['*.example.com'], work_from_screenshots: [] },
    });
    await render();
    const wildcard = el('browser-site-build-urls-*.example.com') as HTMLInputElement;
    expect(wildcard.disabled).toBe(true);
    expect((el('browser-site-trusted-*.example.com') as HTMLInputElement).disabled).toBe(true);
    const notes = el('browser-site-row-*.example.com')?.querySelectorAll('.browser-na') ?? [];
    expect(Array.from(notes).map((n) => n.textContent?.trim())).toEqual([
      'exact sites only',
      'exact sites only',
    ]);
    expect(notes[0].getAttribute('title')).toBe(
      'The agent can build page addresses only for an exact site address.'
    );
    expect(notes[1].getAttribute('title')).toBe(
      'The agent can act without asking only on an exact site address.'
    );
    const exact = el('browser-site-build-urls-https://jira.example.com') as HTMLInputElement;
    expect(exact.disabled).toBe(false);
    expect(el('browser-site-row-https://jira.example.com')?.textContent).not.toContain(
      'exact sites only'
    );
    await check('browser-site-trusted-https://jira.example.com');
    expect(saved().at(-1)?.allowlist[1]).toEqual({
      site: 'https://jira.example.com',
      build_urls: false,
      trusted: true,
      work_from_screenshots: false,
    });
  });

  it('lets a stored wildcard flag be turned off but not on', async () => {
    current = view({
      settings: settings({
        level: 'browse',
        allowlist: [
          { site: '*.example.com', build_urls: true, trusted: false, work_from_screenshots: false },
        ],
      }),
    });
    await render();
    const wildcard = el('browser-site-build-urls-*.example.com') as HTMLInputElement;
    expect(wildcard.checked).toBe(true);
    expect(wildcard.disabled).toBe(false);
    expect(el('browser-site-row-*.example.com')?.textContent).toContain('exact sites only');

    await check('browser-site-build-urls-*.example.com', false);
    expect(saved().at(-1)).toEqual(
      settings({
        level: 'browse',
        allowlist: [
          {
            site: '*.example.com',
            build_urls: false,
            trusted: false,
            work_from_screenshots: false,
          },
        ],
      })
    );
    expect((el('browser-site-build-urls-*.example.com') as HTMLInputElement).disabled).toBe(true);

    const before = saved().length;
    await check('browser-site-build-urls-*.example.com', true);
    expect(saved().length).toBe(before);
  });

  it('shows the error of an invalid rule and keeps the stored settings', async () => {
    current = view({ settings: settings({ level: 'browse' }) });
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
    const row = el('browser-screenshot-row')?.textContent?.replace(/\s+/g, ' ') ?? '';
    expect(row).toContain('Screenshots of added tabs');
    expect(row).toContain(
      'The agent can capture an image of a tab you added. Images go to the model like page text.'
    );
    expect(el('browser-screenshot')?.getAttribute('aria-label')).toBe('Screenshots of added tabs');
    expect(el('browser-protection')?.contains(el('browser-screenshot-row'))).toBe(true);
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
    expect(el('browser-summary')?.textContent).not.toContain('screenshots');
  });

  it('has no screenshot PII line without a PII policy', async () => {
    await render();
    expect(el('browser-screenshot-pii')).toBeNull();
  });

  it('lets a project choose acting before a browser is paired or connected', async () => {
    for (const link of ['unpaired', 'offline'] as const) {
      current = view({
        act_available: false,
        effective_level: 'browse',
        settings: settings({ level: 'browse' }),
      });
      fixture = TestBed.createComponent(BrowserSettingsComponent);
      fixture.componentRef.setInput('link', link);
      await render();
      expect((el('browser-level-act') as HTMLInputElement).disabled).toBe(false);
      expect(el('browser-level-update')).toBeNull();
      expect(el('browser-level-browse-state')).toBeNull();
      expect(el('browser-level-act-state')).toBeNull();
      await check('browser-level-act');
      (el('browser-act-turn-on') as HTMLButtonElement).click();
      await settle();
      expect(saved().at(-1)).toMatchObject({ level: 'act' });
      fixture.destroy();
      calls = [];
    }
  });

  it('starts the summary with pairing or connecting and shows the saved level', async () => {
    const cases = [
      { link: 'unpaired', lead: 'After pairing, the agent can' },
      { link: 'offline', lead: 'When your browser connects, the agent can' },
      { link: 'connected', lead: 'In this project the agent can' },
    ] as const;
    for (const { link, lead } of cases) {
      current = view({
        act_available: link === 'connected',
        effective_level: link === 'connected' ? 'act' : 'browse',
        settings: settings({ level: 'act' }),
      });
      fixture = TestBed.createComponent(BrowserSettingsComponent);
      fixture.componentRef.setInput('link', link);
      await render();
      expect(el('browser-summary-lead')?.textContent?.trim()).toBe(lead);
      expect(el('browser-summary-level')?.textContent?.trim()).toBe('Browse and act');
      expect(el('browser-summary-reason')).toBeNull();
      fixture.destroy();
    }
  });

  it('limits the saved level in the offline summary by read-only and the organization', async () => {
    current = view({
      act_available: false,
      effective_level: 'view',
      read_only: 'integration',
      settings: settings({ level: 'act' }),
    });
    fixture.componentRef.setInput('link', 'offline');
    await render();
    expect(el('browser-summary-level')?.textContent?.trim()).toBe('View only');
    expect(el('browser-level-act-state')).toBeNull();
    fixture.destroy();
    current = view({
      act_available: false,
      effective_level: 'browse',
      organization: {
        max_level: 'browse',
        relaxed: true,
        trusted_sites: true,
        sensitive_pages: [],
        work_from_screenshots: true,
      },
      settings: settings({ level: 'act' }),
    });
    fixture = TestBed.createComponent(BrowserSettingsComponent);
    fixture.componentRef.setInput('link', 'unpaired');
    await render();
    expect(el('browser-summary-level')?.textContent?.trim()).toBe('Browse');
  });

  it('reloads the settings when the browser connection changes, not before', async () => {
    fixture.componentRef.setInput('link', 'offline');
    await render();
    const loads = () => calls.filter((c) => c.cmd === 'browser_settings').length;
    expect(loads()).toBe(1);
    fixture.componentRef.setInput('link', 'offline');
    fixture.detectChanges();
    await settle();
    expect(loads()).toBe(1);
    fixture.componentRef.setInput('link', 'connected');
    fixture.detectChanges();
    await settle();
    expect(loads()).toBe(2);
    expect(calls.at(-1)).toEqual({ cmd: 'browser_settings', args: { project: 'demo' } });
  });

  it('counts the sites where the agent acts without asking in an amber pill', async () => {
    const allowlist = [
      {
        site: 'https://a.example.com',
        build_urls: true,
        trusted: true,
        work_from_screenshots: false,
      },
      {
        site: 'https://b.example.com',
        build_urls: true,
        trusted: true,
        work_from_screenshots: false,
      },
      {
        site: 'https://c.example.com',
        build_urls: true,
        trusted: false,
        work_from_screenshots: false,
      },
    ];
    current = view({ settings: settings({ level: 'act', allowlist }) });
    await render();
    const pill = el('browser-summary-trusted') as HTMLElement;
    expect(pill.textContent?.trim()).toBe('2 without asking');
    expect(pill.classList).toContain('amber');
    fixture.destroy();
    current = view({
      act_available: false,
      effective_level: 'browse',
      settings: settings({ level: 'act', allowlist }),
    });
    fixture = TestBed.createComponent(BrowserSettingsComponent);
    await render();
    expect(el('browser-summary-trusted')).toBeNull();
    fixture.destroy();
    current = view({
      organization: {
        max_level: 'act',
        relaxed: true,
        trusted_sites: false,
        sensitive_pages: [],
        work_from_screenshots: true,
      },
      settings: settings({ level: 'act', allowlist }),
    });
    fixture = TestBed.createComponent(BrowserSettingsComponent);
    await render();
    expect(el('browser-summary-trusted')).toBeNull();
  });

  it('offers acting only to an extension that announced it', async () => {
    current = view({ act_available: false });
    await render();
    expect((el('browser-level-act') as HTMLInputElement).disabled).toBe(true);
    const update = el('browser-level-act-card')?.querySelector(
      '[data-testid="browser-level-update"]'
    );
    expect(update?.textContent?.trim()).toBe(
      'Update the Speedwave extension to let the agent act.'
    );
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
      'Before it acts, it asks you in the Speedwave panel in your browser.',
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
        allowlist: [
          {
            site: 'https://jira.example.com',
            build_urls: false,
            trusted: false,
            work_from_screenshots: false,
          },
        ],
      }),
      organization: {
        max_level: 'act',
        relaxed: false,
        trusted_sites: false,
        sensitive_pages: ['*.bank.example/admin/*'],
        work_from_screenshots: true,
      },
      locks: {
        relaxed: true,
        trusted_sites: ['https://jira.example.com'],
        work_from_screenshots: [],
      },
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
    expect(el('browser-sites')?.contains(el('browser-trusted-org'))).toBe(true);
    expect(el('browser-sensitive-org-*.bank.example/admin/*')?.textContent).toContain(
      'Set by your organization'
    );
    expect(el('browser-sensitive-org-*.bank.example/admin/*')?.querySelector('svg')).not.toBeNull();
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
    expect(el('browser-sensitive-add')?.textContent?.trim()).toBe('Add page');
    expect(el('browser-protection')?.contains(el('browser-sensitive-pages'))).toBe(true);
    const remove = el(
      'browser-sensitive-remove-gitlab.example.com/-/user_settings/*'
    ) as HTMLButtonElement;
    expect(remove.getAttribute('aria-label')).toBe('Remove gitlab.example.com/-/user_settings/*');
    expect(remove.textContent?.trim()).toBe('');
    expect(remove.querySelector('svg')).not.toBeNull();
    remove.click();
    await settle();
    expect(saved().at(-1)?.sensitive_pages).toEqual([]);
  });

  function rule(site: string, flags: Partial<BrowserSiteRule> = {}): BrowserSiteRule {
    return { site, build_urls: false, trusted: false, work_from_screenshots: false, ...flags };
  }

  function ready(overrides: Partial<BrowserSettings> = {}): BrowserSettings {
    return settings({
      level: 'act',
      screenshot: true,
      show_actions: true,
      allowlist: [
        rule('https://speednetpl-my.sharepoint.com'),
        rule('https://gitlab.example.com', { trusted: true }),
        rule('*.atlassian.net'),
      ],
      ...overrides,
    });
  }

  function text(id: string): string {
    return el(id)?.textContent?.replace(/\s+/g, ' ').trim() ?? '';
  }

  async function click(id: string): Promise<void> {
    (el(id) as HTMLButtonElement).click();
    await settle();
  }

  async function choose(value: string): Promise<void> {
    const select = el('browser-screens-site') as HTMLSelectElement;
    select.value = value;
    select.dispatchEvent(new Event('change'));
    await settle();
  }

  async function type(id: string, value: string): Promise<void> {
    const input = el(id) as HTMLInputElement;
    input.value = value;
    input.dispatchEvent(new Event('input'));
    await settle();
  }

  it('shows Work from screenshots collapsed below the site table', async () => {
    current = view({ settings: ready() });
    await render();
    const block = el('browser-screens') as HTMLElement;
    expect(el('browser-sites')?.contains(block)).toBe(true);
    expect(
      el('browser-sites-table')!.compareDocumentPosition(block) & Node.DOCUMENT_POSITION_FOLLOWING
    ).toBeTruthy();
    expect(text('browser-screens-title')).toBe('Work from screenshots off');
    expect(text('browser-screens-desc')).toBe(
      'For apps drawn on a canvas, like Excel Online, Google Sheets or a graphic editor. The agent looks at a picture of the tab and clicks in it. Riskier than Browse and act alone, which fits every other page.'
    );
    expect(text('browser-screens-setup')).toBe('Set up');
    expect(el('browser-screens-facts')).toBeNull();
    expect(el('browser-screens-site')).toBeNull();
  });

  it('lists the facts above the site choice after Set up', async () => {
    current = view({ settings: ready() });
    await render();
    await click('browser-screens-setup');
    const facts = el('browser-screens-facts') as HTMLElement;
    expect(facts.tagName).toBe('DL');
    const pairs = Array.from(facts.querySelectorAll('dt')).map((dt) => [
      dt.textContent?.trim(),
      dt.nextElementSibling?.textContent?.trim(),
    ]);
    expect(pairs).toEqual(SCREEN_FACTS);
    expect(
      facts.compareDocumentPosition(el('browser-screens-site')!) & Node.DOCUMENT_POSITION_FOLLOWING
    ).toBeTruthy();
    expect(text('browser-screens-turn-on')).toBe('Turn on for this site');
    expect(el('browser-screens-conditions')).toBeNull();
    await click('browser-screens-cancel');
    expect(el('browser-screens-facts')).toBeNull();
  });

  it('offers exact sites from the list and says why the others cannot work from screenshots', async () => {
    current = view({
      settings: ready(),
      locks: { relaxed: false, trusted_sites: [], work_from_screenshots: ['*.atlassian.net'] },
    });
    await render();
    await click('browser-screens-setup');
    const options = Array.from((el('browser-screens-site') as HTMLSelectElement).options).map(
      (o) => [o.value, o.textContent?.trim(), o.disabled]
    );
    expect(options).toEqual([
      ['https://speednetpl-my.sharepoint.com', 'speednetpl-my.sharepoint.com', false],
      ['https://gitlab.example.com', 'gitlab.example.com (acts without asking)', true],
      ['*.atlassian.net', '*.atlassian.net (exact sites only)', true],
      ['other', 'Other site…', false],
    ]);
    expect((el('browser-screens-site') as HTMLSelectElement).value).toBe(
      'https://speednetpl-my.sharepoint.com'
    );
    expect(el('browser-screens-adds')).toBeNull();
  });

  it('turns a listed site on and shows it with Turn off, the marker and the summary pill', async () => {
    current = view({ settings: ready() });
    await render();
    await click('browser-screens-setup');
    await click('browser-screens-turn-on');
    expect(saved().at(-1)?.allowlist).toEqual([
      rule('https://speednetpl-my.sharepoint.com', { work_from_screenshots: true }),
      rule('https://gitlab.example.com', { trusted: true }),
      rule('*.atlassian.net'),
    ]);
    expect(el('browser-screens-facts')).toBeNull();
    expect(text('browser-screens-title')).toBe('Work from screenshots on for 1 site');
    const site = el('browser-screens-on-https://speednetpl-my.sharepoint.com') as HTMLElement;
    expect(site.querySelector('.browser-site-addr')?.textContent?.trim()).toBe(
      'speednetpl-my.sharepoint.com'
    );
    expect(text('browser-screens-off-https://speednetpl-my.sharepoint.com')).toBe('Turn off');
    const more = el('browser-screens-more') as HTMLDetailsElement;
    expect(more.tagName).toBe('DETAILS');
    expect(more.open).toBe(false);
    expect(more.querySelector('summary')?.textContent?.trim()).toBe('How the screenshots work');
    expect(more.querySelectorAll('dt')).toHaveLength(SCREEN_FACTS.length);
    expect(text('browser-site-screens-https://speednetpl-my.sharepoint.com')).toBe(
      'from screenshots'
    );
    expect(el('browser-site-screens-https://gitlab.example.com')).toBeNull();
    expect(text('browser-summary-screens')).toBe('works from screenshots on 1 site');

    await click('browser-screens-off-https://speednetpl-my.sharepoint.com');
    expect(saved().at(-1)?.allowlist[0]).toEqual(rule('https://speednetpl-my.sharepoint.com'));
    expect(text('browser-screens-title')).toBe('Work from screenshots off');
    expect(el('browser-summary-screens')).toBeNull();
  });

  it('counts several sites in the summary pill', async () => {
    current = view({
      settings: ready({
        allowlist: [
          rule('https://a.example', { work_from_screenshots: true }),
          rule('https://b.example', { work_from_screenshots: true }),
        ],
      }),
    });
    await render();
    expect(text('browser-summary-screens')).toBe('works from screenshots on 2 sites');
    expect(text('browser-screens-title')).toBe('Work from screenshots on for 2 sites');
  });

  it('adds another site with the flag and its other switches off', async () => {
    current = view({ settings: ready() });
    await render();
    await click('browser-screens-setup');
    await choose('other');
    expect(el('browser-screens-turn-on')?.hasAttribute('disabled')).toBe(true);
    await type('browser-screens-other', `${EXCEL}/x/_layouts/xlviewerinternal.aspx`);
    expect(text('browser-screens-adds')).toBe('Also adds this site to your list.');
    shorten = {
      from: `${EXCEL}/x/_layouts/xlviewerinternal.aspx`,
      to: { site: EXCEL, path_dropped: true },
    };
    await click('browser-screens-turn-on');
    expect(saved().at(-1)?.allowlist.at(-1)).toEqual(
      rule(`${EXCEL}/x/_layouts/xlviewerinternal.aspx`, { work_from_screenshots: true })
    );
    expect(text('browser-site-saved-as')).toContain(`Saved as ${EXCEL}.`);
    expect(el(`browser-screens-on-${EXCEL}`)).not.toBeNull();
  });

  it('turns on the listed site for another address of its origin instead of adding it again', async () => {
    current = view({ settings: ready() });
    await render();
    await click('browser-screens-setup');
    await choose('other');
    await type('browser-screens-other', 'HTTPS://SpeednetPL-my.sharepoint.com/sites/x?y=1');
    expect(el('browser-screens-adds')).toBeNull();
    await click('browser-screens-turn-on');
    expect(saved().at(-1)?.allowlist).toEqual([
      rule('https://speednetpl-my.sharepoint.com', { work_from_screenshots: true }),
      rule('https://gitlab.example.com', { trusted: true }),
      rule('*.atlassian.net'),
    ]);
  });

  it('keeps the choice open and shows the error when the site cannot work from screenshots', async () => {
    current = view({ settings: ready() });
    await render();
    await click('browser-screens-setup');
    await choose('other');
    await type('browser-screens-other', '*.officeapps.live.com');
    saveError = '"*.officeapps.live.com" is a wildcard.';
    await click('browser-screens-turn-on');
    expect(text('browser-settings-error')).toBe('"*.officeapps.live.com" is a wildcard.');
  });

  it('shows only the missing conditions, each with its fix', async () => {
    current = view({
      settings: ready({ level: 'browse', show_actions: false, screenshot: false }),
    });
    await render();
    await click('browser-screens-setup');
    const rows = Array.from(el('browser-screens-conditions')?.querySelectorAll('li') ?? []).map(
      (li) => li.textContent?.replace(/\s+/g, ' ').trim()
    );
    expect(rows).toEqual([
      'Needs Browse and act Change level',
      'Needs "Screenshots of added tabs" Turn on',
    ]);
    expect(el('browser-screens-turn-on')?.hasAttribute('disabled')).toBe(true);

    await click('browser-screens-fix-screenshot');
    expect(saved().at(-1)?.screenshot).toBe(true);
    await click('browser-screens-fix-level');
    expect(el('browser-act-prompt')).not.toBeNull();
    expect(saved().at(-1)?.level).toBe('browse');
    await click('browser-act-turn-on');
    expect(saved().at(-1)?.level).toBe('act');
    expect(el('browser-screens-conditions')).toBeNull();
    expect(el('browser-screens-turn-on')?.hasAttribute('disabled')).toBe(false);
  });

  it('turns a site on with "Show what the agent does" off', async () => {
    current = view({ settings: ready({ show_actions: false }) });
    await render();
    await click('browser-screens-setup');
    expect(el('browser-screens-conditions')).toBeNull();
    expect(el('browser-screens-turn-on')?.hasAttribute('disabled')).toBe(false);
    await click('browser-screens-turn-on');
    expect(saved().at(-1)?.show_actions).toBe(false);
    expect(
      saved()
        .at(-1)
        ?.allowlist.some((rule) => rule.work_from_screenshots)
    ).toBe(true);
  });

  it('keeps a flagged site listed with the conditions it still needs', async () => {
    current = view({
      settings: ready({
        screenshot: false,
        allowlist: [rule(EXCEL, { work_from_screenshots: true })],
      }),
    });
    await render();
    expect(text('browser-screens-title')).toBe('Work from screenshots not on yet');
    expect(el(`browser-screens-on-${EXCEL}`)).not.toBeNull();
    expect(text('browser-screens-conditions')).toBe('Needs "Screenshots of added tabs" Turn on');
    expect(el('browser-summary-screens')).toBeNull();
  });

  it.each([
    [
      'the organization does not allow it',
      { organization: { ...view().organization, work_from_screenshots: false } },
      'Turned off by your organization',
    ],
    [
      'the organization caps the level below acting',
      { organization: { ...view().organization, max_level: 'browse' as const } },
      'Turned off by your organization',
    ],
    ['a PII policy applies', { pii_policy_active: true }, 'Off while the PII policy is on'],
    ['read-only is on', { read_only: 'project' as const }, 'Off while read-only is on'],
  ])('locks the block with the reason when %s', async (_, overrides, reason) => {
    current = view({
      settings: ready({ allowlist: [rule(EXCEL, { work_from_screenshots: true })] }),
      ...overrides,
    });
    await render();
    expect(text('browser-screens-lock')).toBe(reason);
    expect(el('browser-screens-lock')?.querySelector('svg')).not.toBeNull();
    expect(el('browser-screens-setup')).toBeNull();
    expect(el(`browser-screens-on-${EXCEL}`)).toBeNull();
    expect(el('browser-summary-screens')).toBeNull();
  });

  it('does not let a site that works from screenshots act without asking', async () => {
    current = view({
      settings: ready({ allowlist: [rule(EXCEL, { work_from_screenshots: true })] }),
    });
    await render();
    const toggle = el(`browser-site-trusted-${EXCEL}`) as HTMLInputElement;
    expect(toggle.disabled).toBe(true);
    expect(toggle.closest('[title]')?.getAttribute('title')).toBe(
      'The agent asks before every change on a site where it works from screenshots.'
    );
  });

  it('opens Set up with the site the Chrome panel asked for and changes nothing', async () => {
    current = view({ settings: ready() });
    await render();
    tauri.dispatchEvent('browser_screenshots_request', { project: 'other', origin: EXCEL });
    await settle();
    expect(el('browser-screens-facts')).toBeNull();

    tauri.dispatchEvent('browser_screenshots_request', { project: 'demo', origin: EXCEL });
    await settle();
    expect(el('browser-screens-facts')).not.toBeNull();
    const field = el('browser-screens-requested') as HTMLInputElement;
    expect(field.value).toBe(EXCEL);
    expect(field.readOnly).toBe(true);
    expect(el('browser-screens-site')).toBeNull();
    expect(text('browser-screens-adds')).toBe('Also adds this site to your list.');
    expect(saved()).toEqual([]);

    await click('browser-screens-turn-on');
    expect(saved().at(-1)?.allowlist.at(-1)).toEqual(rule(EXCEL, { work_from_screenshots: true }));
    expect(el('browser-screens-requested')).toBeNull();
  });

  it('forgets the panel request on Cancel', async () => {
    current = view({ settings: ready() });
    await render();
    tauri.dispatchEvent('browser_screenshots_request', { project: 'demo', origin: EXCEL });
    await settle();
    await click('browser-screens-cancel');
    expect(el('browser-screens-facts')).toBeNull();
    await click('browser-screens-setup');
    expect(el('browser-screens-requested')).toBeNull();
    expect(el('browser-screens-site')).not.toBeNull();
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

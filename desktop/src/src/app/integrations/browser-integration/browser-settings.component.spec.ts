import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest';
import { ComponentFixture, TestBed } from '@angular/core/testing';
import { provideRouter, Router } from '@angular/router';
import { BrowserSettingsComponent } from './browser-settings.component';
import { TauriService } from '../../services/tauri.service';
import { ProjectStateService } from '../../services/project-state.service';
import { MockTauriService } from '../../testing/mock-tauri.service';
import type { BrowserSettings, BrowserSettingsView } from '../../models/browser';

const NOT_COVERED = [
  'A page can contain text written to mislead the agent.',
  'What the agent reads becomes part of the conversation with the model. Other tools (web fetch, commands, other integrations) can send it elsewhere. No browser level blocks that.',
  'Password fields and saved passwords are hidden from the agent, and text that looks like a token or key is masked. Other text on the page is not.',
  "Speedwave's extension, not Chrome, keeps the agent inside the Speedwave tab group.",
  'A page can open new tabs or move to another site on its own. The agent stops reading a tab when it leaves the sites you allowed.',
  'Another extension, such as a password manager, can pause the agent on a page.',
];
const NOT_COVERED_CLOSING =
  'To reduce the risk: add only the sites the project needs, use a separate browser profile without your personal accounts, and keep other integrations read-only while the agent works with sensitive pages.';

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
    act_available: true,
    ...overrides,
  };
}

describe('BrowserSettingsComponent', () => {
  let fixture: ComponentFixture<BrowserSettingsComponent>;
  let current: BrowserSettingsView;
  let calls: Array<{ cmd: string; args?: Record<string, unknown> }>;
  let saveError: string | null;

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
    const tauri = new MockTauriService();
    tauri.invokeHandler = async (cmd, args) => {
      calls.push({ cmd, args });
      switch (cmd) {
        case 'browser_settings':
          return current;
        case 'set_browser_settings': {
          if (saveError) throw new Error(saveError);
          const next = args?.['settings'] as BrowserSettings;
          current = view({ ...current, settings: next, effective_level: next.level });
          return current;
        }
        case 'get_integration_access':
          return { mode: 'full', global_read_only: false, global_locked: false };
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

  it('offers the two levels with their descriptions', async () => {
    await render();
    const control = el('browser-level')?.textContent ?? '';
    expect(control).toContain('What the agent can do in your browser');
    expect(el('browser-level-view-label')?.textContent?.trim()).toBe('View only');
    expect(control).toContain('Reads the tabs you add. Does not load pages or send input.');
    expect(el('browser-level-browse-label')?.textContent?.trim()).toBe('Browse');
    expect(control).toContain(
      'Also opens pages, follows links and scrolls on the sites allowed for this project. Opening a page can change things on that site: it can mark a message as read, record a visit under your name, or use up a one-time link.'
    );
    expect((el('browser-level-view') as HTMLInputElement).checked).toBe(true);
    expect(el('browser-level-status')).toBeNull();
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

  it('says when read-only mode makes the browser view only and links to the switch', async () => {
    current = view({
      settings: settings({ level: 'browse' }),
      effective_level: 'view',
      read_only: 'project',
    });
    await render();
    expect(el('browser-level-status')?.textContent?.replace(/\s+/g, ' ').trim()).toBe(
      'Currently view only, from read-only mode.'
    );
    const link = el('browser-level-settings-link') as HTMLAnchorElement;
    expect(link.getAttribute('href')).toBe('/settings#section-access');
    const navigate = vi.spyOn(TestBed.inject(Router), 'navigate').mockResolvedValue(true);
    link.click();
    expect(navigate).toHaveBeenCalledWith(['/settings'], { fragment: 'section-access' });
  });

  it('says when the organization makes the browser view only', async () => {
    current = view({
      settings: settings({ level: 'browse' }),
      effective_level: 'view',
      read_only: 'organization',
    });
    await render();
    expect(el('browser-level-status')?.textContent?.trim()).toBe(
      'Currently view only, set by your organization.'
    );
    expect(el('browser-level-settings-link')).toBeNull();
  });

  it('disables the levels above the organization limit and says so', async () => {
    current = view({
      settings: settings({ level: 'browse' }),
      effective_level: 'view',
      organization: { max_level: 'view', relaxed: true, trusted_sites: true, sensitive_pages: [] },
    });
    await render();
    expect((el('browser-level-browse') as HTMLInputElement).disabled).toBe(true);
    expect((el('browser-level-view') as HTMLInputElement).disabled).toBe(false);
    expect(el('browser-level-org')?.textContent?.trim()).toBe(
      'Your organization allows at most View only.'
    );
  });

  it('has no organization line when the organization allows every offered level', async () => {
    current = view({
      organization: {
        max_level: 'browse',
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
});

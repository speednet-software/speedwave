import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest';
import { ComponentFixture, TestBed } from '@angular/core/testing';
import { By } from '@angular/platform-browser';
import { BrowserIntegrationComponent } from './browser-integration.component';
import { BrowserSettingsComponent } from './browser-settings.component';
import { TauriService } from '../../services/tauri.service';
import { ProjectStateService } from '../../services/project-state.service';
import { provideRouter } from '@angular/router';
import { MockTauriService } from '../../testing/mock-tauri.service';
import type { BrowserPairing, BrowserSettingsView, BrowserStatus } from '../../models/browser';

const BANNED_WORDS = /\b(safe|secure|protects)\b/i;

function pairing(overrides: Partial<BrowserPairing> = {}): BrowserPairing {
  return {
    pairing_id: 'p1',
    label: 'Work',
    browser: 'Google Chrome 140',
    created: '2026-12-10T08:00:00.000Z',
    last_seen: '2026-12-10T08:00:00.000Z',
    connected: true,
    ...overrides,
  };
}

const SETTINGS: BrowserSettingsView = {
  settings: {
    level: 'browse',
    sites: 'ask',
    allowlist: [
      {
        site: 'https://example.com',
        build_urls: true,
        trusted: false,
        work_from_screenshots: false,
      },
    ],
    screenshot: true,
    consent: 'careful',
    sensitive_pages: [],
    show_actions: true,
  },
  effective_level: 'view',
  read_only: 'project',
  pii_policy_active: true,
  organization: {
    max_level: 'act',
    relaxed: true,
    trusted_sites: true,
    sensitive_pages: [],
    work_from_screenshots: true,
  },
  locks: { relaxed: false, trusted_sites: [], work_from_screenshots: [] },
  act_available: false,
  shortened_sites: [],
  screenshot_sites: [],
};

function status(overrides: Partial<BrowserStatus> = {}): BrowserStatus {
  return {
    running: true,
    enabled: true,
    bridge_mode: 'ipv6',
    pairing: { pending: false, expires_in_s: 0, unpacked: false },
    pairings: [],
    active_project: 'demo',
    connected: false,
    sessions: [],
    ...overrides,
  };
}

describe('BrowserIntegrationComponent', () => {
  let fixture: ComponentFixture<BrowserIntegrationComponent>;
  let mockTauri: MockTauriService;
  let current: BrowserStatus;
  let calls: Array<{ cmd: string; args?: Record<string, unknown> }>;
  const requestRestartFor = vi.fn();
  let sessionError: string | null;

  async function settle(): Promise<void> {
    await fixture.whenStable();
    await Promise.resolve();
    await Promise.resolve();
    fixture.detectChanges();
  }

  async function render(): Promise<HTMLElement> {
    fixture.componentRef.setInput('project', 'demo');
    fixture.detectChanges();
    await settle();
    return fixture.nativeElement as HTMLElement;
  }

  function byTestId(root: HTMLElement, id: string): HTMLElement | null {
    return root.querySelector(`[data-testid="${id}"]`);
  }

  beforeEach(async () => {
    current = status();
    calls = [];
    requestRestartFor.mockReset();
    sessionError = null;
    mockTauri = new MockTauriService();
    mockTauri.invokeHandler = async (cmd, args) => {
      calls.push({ cmd, args });
      switch (cmd) {
        case 'browser_status':
          return current;
        case 'browser_pairing_start':
          current = status({ pairing: { pending: true, expires_in_s: 120, unpacked: false } });
          return current;
        case 'browser_pairing_confirm':
          if (args?.['code'] !== '123456') throw new Error('The code does not match.');
          current = status({
            pairings: [
              {
                pairing_id: 'p1',
                label: 'Work',
                browser: 'Google Chrome 140',
                created: '2026-12-10T08:00:00.000Z',
                last_seen: '2026-12-10T08:00:00.000Z',
                connected: true,
              },
            ],
          });
          return current;
        case 'browser_pairing_revoke':
          current = status();
          return current;
        case 'set_integration_enabled':
          current = status({ running: false, enabled: false, bridge_mode: null });
          return undefined;
        case 'browser_session_open':
          if (sessionError) throw new Error(sessionError);
          current = status({
            pairings: current.pairings,
            sessions: [
              {
                pairing_id: args?.['pairingId'] as string,
                project: 'demo',
                tabs: 0,
                stopped: false,
                acts: false,
              },
            ],
          });
          return current;
        case 'browser_session_end':
          current = status({ pairings: current.pairings });
          return current;
        case 'browser_session_stop':
          current = status({
            connected: true,
            pairings: current.pairings,
            sessions: current.sessions.map((s) => ({ ...s, stopped: true })),
          });
          return current;
        case 'browser_settings':
          return SETTINGS;
        case 'get_integration_access':
          return { mode: 'full', global_read_only: true, global_locked: false };
        default:
          return undefined;
      }
    };

    await TestBed.configureTestingModule({
      imports: [BrowserIntegrationComponent],
      providers: [
        { provide: TauriService, useValue: mockTauri },
        { provide: ProjectStateService, useValue: { requestRestartFor } },
        provideRouter([]),
      ],
    }).compileComponents();
    fixture = TestBed.createComponent(BrowserIntegrationComponent);
  });

  afterEach(() => {
    fixture.destroy();
  });

  it('starts with the labelled switch and its help while on', async () => {
    const root = await render();
    const row = byTestId(root, 'browser-enable-row') as HTMLElement;
    expect(row.textContent).toContain('Use the browser in this project');
    expect(byTestId(root, 'browser-enable-help')?.textContent?.trim()).toBe(
      'The agent can use your browser with the settings below.'
    );
    const toggle = byTestId(root, 'browser-toggle') as HTMLInputElement;
    expect(toggle.checked).toBe(true);
    expect(toggle.getAttribute('aria-label')).toBe('Use the browser in this project');
    expect(row.querySelector('app-toggle')).not.toBeNull();
    const section = byTestId(root, 'browser-integration') as HTMLElement;
    expect(section.firstElementChild).toBe(row);
    expect(byTestId(root, 'browser-connection')).toBeNull();
  });

  it('shows No browser paired with Pair a browser as the one primary button', async () => {
    const root = await render();
    expect(byTestId(root, 'browser-unpaired')?.textContent).toContain('No browser paired');
    const pair = byTestId(root, 'browser-pair') as HTMLButtonElement;
    expect(pair.textContent?.trim()).toBe('Pair a browser');
    expect(pair.classList).toContain('browser-btn-primary');
    expect(root.querySelectorAll('.browser-btn-primary').length).toBe(1);
    expect(byTestId(root, 'browser-fallback')).toBeNull();
  });

  it('shows the fallback marker when the bridge runs on IPv4', async () => {
    current = status({ bridge_mode: 'ipv4_fallback' });
    const root = await render();
    expect(byTestId(root, 'browser-fallback')?.textContent?.trim()).toBe(
      'Browser channel in fallback mode (IPv6 unavailable).'
    );
  });

  it('reports a session with its tab count', async () => {
    current = status({
      connected: true,
      sessions: [
        {
          pairing_id: 'AAAAAAAAAAAAAAAAAAAAAA',
          project: 'other',
          tabs: 5,
          stopped: false,
          acts: false,
        },
        {
          pairing_id: 'BBBBBBBBBBBBBBBBBBBBBB',
          project: 'demo',
          tabs: 2,
          stopped: false,
          acts: false,
        },
      ],
    });
    current = { ...current, pairings: [pairing({ pairing_id: 'BBBBBBBBBBBBBBBBBBBBBB' })] };
    const root = await render();
    expect(byTestId(root, 'browser-session-tabs')?.textContent?.trim()).toBe('2 tabs');
    expect(byTestId(root, 'browser-session')?.textContent).toContain('Session open in demo');
  });

  it('leaves only the switch row while the integration is off', async () => {
    current = status({ running: false, enabled: false, bridge_mode: null });
    const root = await render();
    expect(byTestId(root, 'browser-enable-help')?.textContent?.trim()).toBe(
      'Off. The agent has no access to your browser. Your settings stay.'
    );
    expect((byTestId(root, 'browser-toggle') as HTMLInputElement).checked).toBe(false);
    expect(byTestId(root, 'browser-pair')).toBeNull();
    expect(byTestId(root, 'browser-pairing-block')).toBeNull();
    expect(root.querySelector('app-browser-settings')).toBeNull();
    const section = byTestId(root, 'browser-integration') as HTMLElement;
    expect(section.children.length).toBe(1);
  });

  it('leaves only the switch row in a project with the browser off while another project keeps the bridge running', async () => {
    current = status({ running: true, enabled: false });
    const root = await render();
    expect((byTestId(root, 'browser-toggle') as HTMLInputElement).checked).toBe(false);
    expect(byTestId(root, 'browser-pairing-block')).toBeNull();
    expect(byTestId(root, 'browser-pair')).toBeNull();
    expect(root.querySelector('app-browser-settings')).toBeNull();
    const section = byTestId(root, 'browser-integration') as HTMLElement;
    expect(section.children.length).toBe(1);
  });

  it('pairs with the code the panel shows and lists the paired browser', async () => {
    const root = await render();
    byTestId(root, 'browser-pair')?.click();
    await settle();
    const input = byTestId(root, 'browser-code') as HTMLInputElement;
    expect(input).not.toBeNull();
    const connect = byTestId(root, 'browser-connect') as HTMLButtonElement;
    expect(connect.disabled).toBe(true);
    input.value = '12-34 56';
    input.dispatchEvent(new Event('input'));
    fixture.detectChanges();
    expect(connect.disabled).toBe(false);
    connect.click();
    await settle();
    expect(calls).toContainEqual({ cmd: 'browser_pairing_confirm', args: { code: '123456' } });
    const pairings = root.querySelectorAll('[data-testid="browser-pairing"]');
    expect(pairings.length).toBe(1);
    expect(pairings[0].textContent).toContain('Work');
    expect(byTestId(root, 'browser-error')).toBeNull();
  });

  it('warns while the browser waiting for the code runs the manually loaded extension', async () => {
    current = status({ pairing: { pending: true, expires_in_s: 100, unpacked: false } });
    const root = await render();
    expect(byTestId(root, 'browser-unpacked')).toBeNull();
    current = status({ pairing: { pending: true, expires_in_s: 90, unpacked: true } });
    fixture.componentRef.setInput('project', 'other');
    fixture.detectChanges();
    await settle();
    expect(byTestId(root, 'browser-unpacked')?.textContent).toContain(
      'The extension was loaded manually'
    );
  });

  it('shows the error of a wrong code', async () => {
    const root = await render();
    byTestId(root, 'browser-pair')?.click();
    await settle();
    const input = byTestId(root, 'browser-code') as HTMLInputElement;
    input.value = '000000';
    input.dispatchEvent(new Event('input'));
    fixture.detectChanges();
    (byTestId(root, 'browser-connect') as HTMLButtonElement).click();
    await settle();
    expect(byTestId(root, 'browser-error')?.textContent).toContain('The code does not match.');
  });

  it('removes a paired browser by its id only after the confirmation', async () => {
    current = status({
      pairings: [
        {
          pairing_id: 'p1',
          label: 'Work',
          browser: 'Google Chrome 140',
          created: '2026-12-10T08:00:00.000Z',
          last_seen: '2026-12-10T08:00:00.000Z',
          connected: false,
        },
      ],
    });
    const root = await render();
    const remove = byTestId(root, 'browser-disconnect');
    expect(remove?.textContent?.trim()).toBe('Remove pairing');
    remove?.click();
    await settle();
    expect(calls.some((c) => c.cmd === 'browser_pairing_revoke')).toBe(false);
    expect(byTestId(root, 'browser-remove-confirm-text')?.textContent?.trim()).toBe(
      'The browser will need a new pairing code.'
    );
    byTestId(root, 'browser-remove-cancel')?.click();
    await settle();
    expect(byTestId(root, 'browser-remove-confirm')).toBeNull();
    expect(calls.some((c) => c.cmd === 'browser_pairing_revoke')).toBe(false);

    byTestId(root, 'browser-disconnect')?.click();
    await settle();
    byTestId(root, 'browser-remove-confirm')?.click();
    await settle();
    expect(calls).toContainEqual({ cmd: 'browser_pairing_revoke', args: { pairingId: 'p1' } });
    expect(root.querySelectorAll('[data-testid="browser-pairing"]').length).toBe(0);
  });

  it('switches the integration for the project and asks for a restart', async () => {
    const root = await render();
    byTestId(root, 'browser-toggle')?.click();
    await settle();
    expect(calls).toContainEqual({
      cmd: 'set_integration_enabled',
      args: { project: 'demo', service: 'browser', enabled: false },
    });
    expect(requestRestartFor).toHaveBeenCalledWith('demo');
    expect((byTestId(root, 'browser-toggle') as HTMLInputElement).checked).toBe(false);
  });

  it('turns the integration on from the switch row and asks for a restart', async () => {
    current = status({ running: false, enabled: false, bridge_mode: null });
    const root = await render();
    byTestId(root, 'browser-toggle')?.click();
    await settle();
    expect(calls).toContainEqual({
      cmd: 'set_integration_enabled',
      args: { project: 'demo', service: 'browser', enabled: true },
    });
    expect(requestRestartFor).toHaveBeenCalledWith('demo');
  });

  it('polls the status while it is shown and stops once destroyed', async () => {
    vi.useFakeTimers();
    try {
      fixture.destroy();
      fixture = TestBed.createComponent(BrowserIntegrationComponent);
      await render();
      const polls = () => calls.filter((c) => c.cmd === 'browser_status').length;
      const before = polls();
      await vi.advanceTimersByTimeAsync(4000);
      expect(polls()).toBe(before + 2);
      fixture.destroy();
      await vi.advanceTimersByTimeAsync(4000);
      expect(polls()).toBe(before + 2);
    } finally {
      vi.useRealTimers();
    }
  });

  it('says where to load the extension from while no browser is paired', async () => {
    const root = await render();
    expect(byTestId(root, 'browser-pair-hint')?.textContent?.trim()).toBe(
      'Open the Speedwave panel in your browser, then enter its code here. Load the extension from a folder outside your Speedwave projects: the agent can change files inside a project.'
    );
  });

  it('keeps the extension hint during pairing and drops it once a browser is paired', async () => {
    current = status({
      pairings: [pairing()],
      pairing: { pending: true, expires_in_s: 120, unpacked: false },
    });
    const root = await render();
    expect(byTestId(root, 'browser-pair-hint')).not.toBeNull();
    current = status({ pairings: [pairing()] });
    fixture.destroy();
    fixture = TestBed.createComponent(BrowserIntegrationComponent);
    const paired = await render();
    expect(byTestId(paired, 'browser-pair-hint')).toBeNull();
  });

  it('marks a paired browser that is not connected and tells how to connect it', async () => {
    current = status({
      pairings: [pairing(), pairing({ pairing_id: 'p2', label: 'Home', connected: false })],
    });
    const root = await render();
    const rows = root.querySelectorAll('[data-testid="browser-pairing"]');
    expect(rows[0].querySelector('[data-testid="browser-pairing-state"]')).toBeNull();
    expect(rows[0].querySelector('[data-testid="browser-pairing-offline-help"]')).toBeNull();
    expect(
      rows[1].querySelector('[data-testid="browser-pairing-state"]')?.textContent?.trim()
    ).toBe('not connected');
    expect(
      rows[1].querySelector('[data-testid="browser-pairing-offline-help"]')?.textContent?.trim()
    ).toBe('Open your browser to connect.');
  });

  it('names the browser once when its label already is the browser name', async () => {
    current = status({
      pairings: [pairing({ label: 'Google Chrome 140', browser: 'Google Chrome 140' })],
    });
    const root = await render();
    const row = byTestId(root, 'browser-pairing') as HTMLElement;
    expect(byTestId(row, 'browser-pairing-name')?.textContent?.trim()).toBe('Google Chrome 140');
    expect(byTestId(row, 'browser-pairing-browser')).toBeNull();
    expect(row.textContent?.split('Google Chrome 140').length).toBe(2);
  });

  it('shows Start session as the one primary button and the others as ghost buttons', async () => {
    current = status({ connected: true, pairings: [pairing()] });
    const root = await render();
    expect(root.querySelectorAll('.browser-btn-primary').length).toBe(1);
    expect(byTestId(root, 'browser-session-start')?.classList).toContain('browser-btn-primary');
    expect(byTestId(root, 'browser-disconnect')?.classList).toContain('browser-btn-ghost');
    const another = byTestId(root, 'browser-pair') as HTMLElement;
    expect(another.textContent?.trim()).toBe('Pair another browser');
    expect(another.classList).toContain('browser-btn-ghost');
    byTestId(root, 'browser-disconnect')?.click();
    await settle();
    expect(byTestId(root, 'browser-remove-cancel')?.classList).toContain('browser-btn-ghost');
  });

  it('passes whether a browser is paired and connected to the settings', async () => {
    const linkOf = async (next: BrowserStatus): Promise<string> => {
      current = next;
      fixture.destroy();
      fixture = TestBed.createComponent(BrowserIntegrationComponent);
      await render();
      return fixture.debugElement
        .query(By.directive(BrowserSettingsComponent))
        .componentInstance.link();
    };
    expect(await linkOf(status())).toBe('unpaired');
    expect(await linkOf(status({ pairings: [pairing({ connected: false })] }))).toBe('offline');
    expect(await linkOf(status({ connected: true, pairings: [pairing()] }))).toBe('connected');
  });
  it('starts a session only from a connected browser without one', async () => {
    current = status({
      connected: true,
      pairings: [pairing(), pairing({ pairing_id: 'p2', label: 'Home', connected: false })],
    });
    const root = await render();
    const starts = root.querySelectorAll('[data-testid="browser-session-start"]');
    expect(starts.length).toBe(1);
    (starts[0] as HTMLButtonElement).click();
    await settle();
    expect(calls).toContainEqual({ cmd: 'browser_session_open', args: { pairingId: 'p1' } });
    expect(byTestId(root, 'browser-session')?.textContent).toContain('demo');
    expect(root.querySelectorAll('[data-testid="browser-session-start"]').length).toBe(0);
  });

  it('shows the error of a session that cannot start', async () => {
    current = status({ connected: true, pairings: [pairing()] });
    sessionError =
      'This browser or the active project already has a Speedwave session. End it first.';
    const root = await render();
    (byTestId(root, 'browser-session-start') as HTMLButtonElement).click();
    await settle();
    expect(byTestId(root, 'browser-error')?.textContent).toContain(
      'already has a Speedwave session'
    );
  });

  it('shows a session with its project, tabs and stop, and ends it', async () => {
    current = status({
      connected: true,
      pairings: [pairing()],
      sessions: [{ pairing_id: 'p1', project: 'other', tabs: 3, stopped: true, acts: false }],
    });
    const root = await render();
    const session = byTestId(root, 'browser-session');
    expect(session?.textContent?.replace(/\s+/g, ' ')).toContain('Session open in other');
    expect(byTestId(root, 'browser-session-tabs')?.textContent?.trim()).toBe('3 tabs');
    expect(byTestId(root, 'browser-session-stopped')?.textContent?.trim()).toBe('Paused');
    (byTestId(root, 'browser-session-end') as HTMLButtonElement).click();
    await settle();
    expect(calls).toContainEqual({ cmd: 'browser_session_end', args: { pairingId: 'p1' } });
    expect(byTestId(root, 'browser-session')).toBeNull();
  });

  it('names the paired browser, when it was paired and whether it is connected', async () => {
    current = status({
      connected: true,
      pairings: [
        pairing({ created: '2026-12-10T12:00:00.000Z' }),
        pairing({ pairing_id: 'p2', label: 'Home', connected: false }),
      ],
    });
    const root = await render();
    const rows = root.querySelectorAll('[data-testid="browser-pairing"]');
    expect(rows[0].textContent).toContain('Work');
    expect(rows[0].textContent).toContain('Google Chrome 140');
    expect(
      rows[0].querySelector('[data-testid="browser-pairing-created"]')?.textContent?.trim()
    ).toBe('paired 10 Dec');
    expect(rows[0].querySelector('[data-testid="browser-pairing-dot"]')?.classList).toContain(
      'green'
    );
    expect(rows[1].querySelector('[data-testid="browser-pairing-dot"]')?.classList).not.toContain(
      'green'
    );
    expect(byTestId(root, 'browser-pair')?.textContent?.trim()).toBe('Pair another browser');
  });

  it('counts a single tab without a plural', async () => {
    current = status({
      connected: true,
      pairings: [pairing()],
      sessions: [{ pairing_id: 'p1', project: 'demo', tabs: 1, stopped: false, acts: false }],
    });
    const root = await render();
    expect(byTestId(root, 'browser-session-tabs')?.textContent?.trim()).toBe('1 tab');
  });

  it('has no stopped marker on a running session', async () => {
    current = status({
      connected: true,
      pairings: [pairing()],
      sessions: [{ pairing_id: 'p1', project: 'demo', tabs: 1, stopped: false, acts: false }],
    });
    const root = await render();
    expect(byTestId(root, 'browser-session')).not.toBeNull();
    expect(byTestId(root, 'browser-session-stopped')).toBeNull();
  });

  it('tells where to add tabs only while a running session has none', async () => {
    current = status({
      connected: true,
      pairings: [pairing()],
      sessions: [{ pairing_id: 'p1', project: 'demo', tabs: 0, stopped: false, acts: false }],
    });
    const root = await render();
    expect(byTestId(root, 'browser-session-hint')?.textContent?.trim()).toBe(
      'Add tabs in the Speedwave panel in your browser.'
    );
    expect(byTestId(root, 'browser-session-end')?.textContent?.trim()).toBe('End session');
  });

  it('stops an acting session from Desktop and leaves the resume to the browser', async () => {
    current = status({
      connected: true,
      pairings: [pairing()],
      sessions: [{ pairing_id: 'p1', project: 'demo', tabs: 1, stopped: false, acts: true }],
    });
    const root = await render();
    expect(byTestId(root, 'browser-session-resume-hint')).toBeNull();
    const stop = byTestId(root, 'browser-session-stop') as HTMLButtonElement;
    expect(stop.textContent?.trim()).toBe('Pause');
    expect(stop.getAttribute('title')).toBe(
      'Pauses the agent in this browser. Resume it in the Speedwave panel in your browser.'
    );
    stop.click();
    await settle();
    expect(calls).toContainEqual({ cmd: 'browser_session_stop', args: { pairingId: 'p1' } });
    expect(byTestId(root, 'browser-session-stopped')?.textContent?.trim()).toBe('Paused');
    expect(byTestId(root, 'browser-session-stop')).toBeNull();
    expect(byTestId(root, 'browser-session-resume-hint')?.textContent?.trim()).toBe(
      'Resume in the Speedwave panel in your browser.'
    );
  });

  it('offers no Desktop stop to a session that cannot act', async () => {
    current = status({
      connected: true,
      pairings: [pairing()],
      sessions: [{ pairing_id: 'p1', project: 'demo', tabs: 1, stopped: false, acts: false }],
    });
    const root = await render();
    expect(byTestId(root, 'browser-session-stop')).toBeNull();
  });

  it('gives no tab hint for a stopped session', async () => {
    current = status({
      connected: true,
      pairings: [pairing()],
      sessions: [{ pairing_id: 'p1', project: 'demo', tabs: 0, stopped: true, acts: false }],
    });
    const root = await render();
    expect(byTestId(root, 'browser-session-hint')).toBeNull();
  });

  it('puts Pair a browser before the settings while nothing is paired', async () => {
    const root = await render();
    const pair = byTestId(root, 'browser-pair') as HTMLElement;
    const settings = root.querySelector('app-browser-settings') as Element;
    expect(pair).not.toBeNull();
    expect(settings).not.toBeNull();
    expect(pair.compareDocumentPosition(settings) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  });

  it('shows the project settings while the integration is on', async () => {
    const root = await render();
    await settle();
    expect(calls).toContainEqual({ cmd: 'browser_settings', args: { project: 'demo' } });
    expect(byTestId(root, 'browser-settings')).not.toBeNull();
  });

  it('hides the project settings while the integration is off', async () => {
    current = status({ running: false, enabled: false, bridge_mode: null });
    const root = await render();
    expect(byTestId(root, 'browser-settings')).toBeNull();
  });

  it('uses none of the words safe, secure or protects', async () => {
    current = status({
      bridge_mode: 'ipv4_fallback',
      connected: true,
      pairings: [pairing(), pairing({ pairing_id: 'p2', label: 'Home', connected: false })],
      sessions: [{ pairing_id: 'p1', project: 'demo', tabs: 2, stopped: true, acts: false }],
    });
    const root = await render();
    await settle();
    const shown = [
      root.textContent ?? '',
      ...Array.from(root.querySelectorAll('[aria-label],[placeholder],[title]')).flatMap((e) => [
        e.getAttribute('aria-label') ?? '',
        e.getAttribute('placeholder') ?? '',
        e.getAttribute('title') ?? '',
      ]),
    ].join('\n');
    expect(shown).toContain('What these settings do not protect against');
    expect(shown).not.toMatch(BANNED_WORDS);
    byTestId(root, 'browser-pair')?.click();
    await settle();
    expect(byTestId(root, 'browser-code')).not.toBeNull();
    expect(root.textContent ?? '').not.toMatch(BANNED_WORDS);
  });
});

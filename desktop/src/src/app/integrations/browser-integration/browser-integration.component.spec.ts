import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest';
import { ComponentFixture, TestBed } from '@angular/core/testing';
import { BrowserIntegrationComponent } from './browser-integration.component';
import { TauriService } from '../../services/tauri.service';
import { ProjectStateService } from '../../services/project-state.service';
import { MockTauriService } from '../../testing/mock-tauri.service';
import type { BrowserStatus } from '../../models/browser';

function status(overrides: Partial<BrowserStatus> = {}): BrowserStatus {
  return {
    running: true,
    enabled: true,
    bridge_mode: 'ipv6',
    pairing: { pending: false, expires_in_s: 0, unpacked: false },
    pairings: [],
    connected: false,
    session: null,
    ...overrides,
  };
}

describe('BrowserIntegrationComponent', () => {
  let fixture: ComponentFixture<BrowserIntegrationComponent>;
  let mockTauri: MockTauriService;
  let current: BrowserStatus;
  let calls: Array<{ cmd: string; args?: Record<string, unknown> }>;
  const requestRestart = vi.fn();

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
    requestRestart.mockReset();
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
        default:
          return undefined;
      }
    };

    await TestBed.configureTestingModule({
      imports: [BrowserIntegrationComponent],
      providers: [
        { provide: TauriService, useValue: mockTauri },
        { provide: ProjectStateService, useValue: { requestRestart } },
      ],
    }).compileComponents();
    fixture = TestBed.createComponent(BrowserIntegrationComponent);
  });

  afterEach(() => {
    fixture.destroy();
  });

  it('shows the connection state and the pair button while running', async () => {
    const root = await render();
    expect(byTestId(root, 'browser-connection')?.textContent?.trim()).toBe('Waiting for Chrome');
    expect(byTestId(root, 'browser-pair')).not.toBeNull();
    expect(byTestId(root, 'browser-fallback')).toBeNull();
  });

  it('shows the fallback marker when the bridge runs on IPv4', async () => {
    current = status({ bridge_mode: 'ipv4_fallback' });
    const root = await render();
    expect(byTestId(root, 'browser-fallback')?.textContent?.trim()).toBe(
      'Channel in fallback mode (IPv6 unavailable)'
    );
  });

  it('reports a session with its tab count', async () => {
    current = status({ connected: true, session: { project: 'demo', tabs: 2 } });
    const root = await render();
    expect(byTestId(root, 'browser-connection')?.textContent?.trim()).toBe(
      'Connected, 2 tab(s) shared'
    );
  });

  it('hides the pairing controls while the integration is off', async () => {
    current = status({ running: false, enabled: false, bridge_mode: null });
    const root = await render();
    expect(byTestId(root, 'browser-connection')?.textContent?.trim()).toBe('Off');
    expect(byTestId(root, 'browser-pair')).toBeNull();
    expect(byTestId(root, 'browser-toggle')?.getAttribute('aria-pressed')).toBe('false');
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

  it('disconnects a paired browser by its id', async () => {
    current = status({
      pairings: [
        {
          pairing_id: 'p1',
          label: 'Work',
          browser: 'Google Chrome 140',
          created: '2026-12-10T08:00:00.000Z',
          last_seen: '2026-12-10T08:00:00.000Z',
        },
      ],
    });
    const root = await render();
    byTestId(root, 'browser-disconnect')?.click();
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
    expect(requestRestart).toHaveBeenCalledTimes(1);
    expect(byTestId(root, 'browser-connection')?.textContent?.trim()).toBe('Off');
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
});

import { describe, it, expect, beforeEach, afterEach } from 'vitest';
import { ComponentFixture, TestBed } from '@angular/core/testing';
import { provideRouter } from '@angular/router';
import { By } from '@angular/platform-browser';
import { BrowserViewComponent } from './browser-view.component';
import { BrowserIntegrationComponent } from '../integrations/browser-integration/browser-integration.component';
import { TauriService } from '../services/tauri.service';
import { ProjectStateService } from '../services/project-state.service';
import { MockTauriService } from '../testing/mock-tauri.service';
import type { BrowserSettingsView, BrowserStatus } from '../models/browser';

const STATUS: BrowserStatus = {
  running: true,
  enabled: true,
  bridge_mode: 'ipv6',
  pairing: { pending: false, expires_in_s: 0, unpacked: false },
  pairings: [],
  default_project: 'alpha',
  connected: false,
  sessions: [],
};

const SETTINGS: BrowserSettingsView = {
  settings: {
    level: 'browse',
    sites: 'ask',
    allowlist: [],
    screenshot: true,
    consent: 'careful',
    sensitive_pages: [],
    show_actions: true,
  },
  effective_level: 'browse',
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
  act_available: false,
  shortened_sites: [],
  screenshot_sites: [],
};

describe('BrowserViewComponent', () => {
  let fixture: ComponentFixture<BrowserViewComponent>;
  let projectState: ProjectStateService;
  let settingsCalls: unknown[];

  async function settle(): Promise<void> {
    for (let i = 0; i < 5; i++) {
      await fixture.whenStable();
      await Promise.resolve();
      fixture.detectChanges();
    }
  }

  function root(): HTMLElement {
    return fixture.nativeElement as HTMLElement;
  }

  function integration(): BrowserIntegrationComponent | undefined {
    return fixture.debugElement.query(By.directive(BrowserIntegrationComponent))?.componentInstance;
  }

  beforeEach(async () => {
    settingsCalls = [];
    const mockTauri = new MockTauriService();
    mockTauri.invokeHandler = async (cmd: string, args?: Record<string, unknown>) => {
      if (cmd === 'browser_status') return STATUS;
      if (cmd === 'browser_settings') {
        settingsCalls.push(args?.['project']);
        return SETTINGS;
      }
      if (cmd === 'get_integration_access')
        return { mode: 'full', global_read_only: false, global_locked: false };
      if (cmd === 'list_projects') return { projects: [], default_project: null };
      return undefined;
    };
    await TestBed.configureTestingModule({
      imports: [BrowserViewComponent],
      providers: [{ provide: TauriService, useValue: mockTauri }, provideRouter([])],
    }).compileComponents();
    projectState = TestBed.inject(ProjectStateService);
    projectState.defaultProject.set('alpha');
    fixture = TestBed.createComponent(BrowserViewComponent);
  });

  afterEach(() => {
    fixture.destroy();
  });

  it('renders the browser integration with the default project and its settings', async () => {
    fixture.detectChanges();
    await settle();
    expect(root().querySelector('[data-testid="browser-integration"]')).not.toBeNull();
    expect(integration()?.project()).toBe('alpha');
    expect(root().querySelector('[data-testid="browser-settings"]')).not.toBeNull();
    expect(settingsCalls).toEqual(['alpha']);
  });

  it('puts only the title, the lede and the project in the header', async () => {
    fixture.detectChanges();
    await settle();
    const header = root().querySelector('[data-testid="browser-header"]');
    expect(header?.querySelector('[data-testid="browser-view-title"]')?.textContent?.trim()).toBe(
      'Browser'
    );
    expect(header?.querySelector('[data-testid="browser-view-lede"]')?.textContent?.trim()).toBe(
      'The agent works in your browser (Chrome, Edge or Brave), in the tabs you share with it.'
    );
    expect(header?.querySelector('[data-testid="browser-project"]')?.textContent).toContain(
      'alpha'
    );
    expect(header?.querySelector('button, select')).toBeNull();
    expect(header?.querySelector('[data-testid="browser-toggle"]')).toBeNull();
    expect(header?.querySelector('[data-testid="browser-enable-row"]')).toBeNull();
    expect(
      root().querySelector('[data-testid="browser-integration"] [data-testid="browser-project"]')
    ).toBeNull();
    expect(
      root().querySelector('[data-testid="browser-view-body"] [data-testid="browser-toggle"]')
    ).not.toBeNull();
  });

  it('builds the browser integration anew when the default project changes', async () => {
    fixture.detectChanges();
    await settle();
    const before = root().querySelector('app-browser-integration');
    expect(before).not.toBeNull();

    projectState.defaultProject.set('beta');
    fixture.detectChanges();
    await settle();

    const after = root().querySelector('app-browser-integration');
    expect(after).not.toBeNull();
    expect(after).not.toBe(before);
    expect(integration()?.project()).toBe('beta');
    expect(root().querySelector('[data-testid="browser-project"]')?.textContent).toContain('beta');
    expect(settingsCalls).toEqual(['alpha', 'beta']);
  });

  it('renders the browser integration without a project when there is no default project', async () => {
    projectState.defaultProject.set(null);
    fixture.detectChanges();
    await settle();
    expect(root().querySelector('[data-testid="browser-integration"]')).not.toBeNull();
    expect(integration()?.project()).toBeNull();
    expect(root().querySelector('[data-testid="browser-settings"]')).toBeNull();
    expect(settingsCalls).toEqual([]);
  });
});

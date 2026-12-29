import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import { signal } from '@angular/core';
import { ComponentFixture, TestBed } from '@angular/core/testing';
import { Router, RouterModule } from '@angular/router';
import { SettingsComponent } from './settings.component';
import { TauriService } from '../services/tauri.service';
import { FeatureFlagsService } from '../services/feature-flags.service';
import { ThemeService, THEME_IDS, THEME_MODES } from '../services/theme.service';
import { MockTauriService } from '../testing/mock-tauri.service';
import { FakeFeatureFlagsService } from '../testing/fake-feature-flags.service';
import { SettingsDirtyService } from './settings-dirty.service';

function setupMockTauri(mockTauri: MockTauriService): void {
  mockTauri.invokeHandler = async (cmd: string) => {
    switch (cmd) {
      case 'get_llm_config':
        return { provider: 'anthropic', model: null, base_url: null, default_base_url: null };
      case 'get_update_settings':
        return { auto_check: true, check_interval_hours: 24 };
      case 'get_platform':
        return 'darwin';
      case 'get_notification_settings':
        return {
          prefs: { enabled: true, turn_finished: true, awaiting_input: true, session_error: true },
          permission: 'granted',
        };
      case 'get_auth_status':
        return { api_key_configured: false, oauth_authenticated: false };
      case 'list_transcripts':
        return [];
      case 'get_keep_awake':
        return true;
      case 'get_access_settings':
        return { read_only: false, read_only_locked: false };
      default:
        return undefined;
    }
  };
}

describe('SettingsComponent', () => {
  let component: SettingsComponent;
  let fixture: ComponentFixture<SettingsComponent>;
  let mockTauri: MockTauriService;
  let flags: FakeFeatureFlagsService;

  beforeEach(async () => {
    flags = new FakeFeatureFlagsService();
    mockTauri = new MockTauriService();
    setupMockTauri(mockTauri);

    await TestBed.configureTestingModule({
      imports: [SettingsComponent, RouterModule.forRoot([])],
      providers: [
        { provide: TauriService, useValue: mockTauri },
        { provide: FeatureFlagsService, useValue: flags },
      ],
    }).compileComponents();

    fixture = TestBed.createComponent(SettingsComponent);
    component = fixture.componentInstance;
  });

  afterEach(() => {
    component.ngOnDestroy();
  });

  it('should create', () => {
    expect(component).toBeTruthy();
  });

  it('does not mount its own pending changes bar', async () => {
    fixture.detectChanges();
    await fixture.whenStable();
    expect(fixture.nativeElement.querySelector('app-pending-changes-bar')).toBeNull();
  });

  it('renders the system-health link in the header (mockup-aligned)', async () => {
    component.ngOnInit();
    await fixture.whenStable();
    fixture.changeDetectorRef.markForCheck();
    fixture.detectChanges();
    const link = fixture.nativeElement.querySelector('[data-testid="settings-system-health-link"]');
    expect(link).not.toBeNull();
    expect(link.getAttribute('href')).toBe('/logs');
    expect(link.textContent).toContain('system health');
  });

  it('does not embed a system-health view inline (moved to /logs)', async () => {
    component.ngOnInit();
    await fixture.whenStable();
    fixture.changeDetectorRef.markForCheck();
    fixture.detectChanges();
    const healthEl = fixture.nativeElement.querySelector('app-system-health');
    expect(healthEl).toBeNull();
  });

  it('renders no project settings sections', async () => {
    component.ngOnInit();
    await fixture.whenStable();
    fixture.changeDetectorRef.markForCheck();
    fixture.detectChanges();
    for (const selector of ['app-llm-provider', 'app-security-section', 'app-access-section']) {
      expect(fixture.nativeElement.querySelector(selector)).toBeNull();
    }
  });

  it('renders the link to the settings of one project next to the system-health link', async () => {
    fixture.detectChanges();
    const link = fixture.nativeElement.querySelector('[data-testid="settings-projects-link"]');
    expect(link.getAttribute('href')).toBe('/projects');
    expect(link.nextElementSibling?.nextElementSibling?.getAttribute('data-testid')).toBe(
      'settings-system-health-link'
    );
  });

  it('renders AdvancedSectionComponent', () => {
    fixture.detectChanges();
    const advancedEl = fixture.nativeElement.querySelector('app-advanced-section');
    expect(advancedEl).not.toBeNull();
  });

  it.each([
    ['transcription', 'app-transcription-section'],
    ['notifications', 'app-notifications-section'],
    ['sleep', 'app-sleep-section'],
    ['plugin catalog', 'app-plugin-catalog'],
    ['update', 'app-update-section'],
    ['experimental features', 'app-experimental-section'],
  ])('renders the %s section whichever flags are on', (_name, selector) => {
    fixture.detectChanges();
    expect(fixture.nativeElement.querySelector(selector)).not.toBeNull();
    flags.setFlag('office', true);
    flags.setFlag('telemetry_settings', true);
    fixture.detectChanges();
    expect(fixture.nativeElement.querySelector(selector)).not.toBeNull();
  });

  it('hides TelemetrySectionComponent while telemetry_settings is off', () => {
    fixture.detectChanges();
    expect(fixture.nativeElement.querySelector('app-telemetry-section')).toBeNull();
  });

  it('shows TelemetrySectionComponent once telemetry_settings turns on, and hides it again', () => {
    fixture.detectChanges();
    flags.setFlag('telemetry_settings', true);
    fixture.detectChanges();
    expect(fixture.nativeElement.querySelector('app-telemetry-section')).not.toBeNull();
    flags.setFlag('telemetry_settings', false);
    fixture.detectChanges();
    expect(fixture.nativeElement.querySelector('app-telemetry-section')).toBeNull();
  });

  it('keeps the telemetry section independent of the office flag', () => {
    flags.setFlag('office', true);
    fixture.detectChanges();
    expect(fixture.nativeElement.querySelector('app-telemetry-section')).toBeNull();
  });

  it('renders the sections in the specified order', () => {
    flags.setFlag('telemetry_settings', true);
    fixture.detectChanges();
    const tags = Array.from(
      (fixture.nativeElement as HTMLElement).querySelectorAll(
        'app-plugin-catalog, app-update-section, app-notifications-section, app-sleep-section, app-transcription-section, [data-testid="settings-section-appearance"], app-experimental-section, app-telemetry-section, app-advanced-section'
      )
    ).map((el) => el.getAttribute('data-testid') ?? el.tagName.toLowerCase());
    expect(tags).toEqual([
      'app-plugin-catalog',
      'app-update-section',
      'app-notifications-section',
      'app-sleep-section',
      'app-transcription-section',
      'settings-section-appearance',
      'app-experimental-section',
      'app-telemetry-section',
      'app-advanced-section',
    ]);
  });

  it('turning on telemetry_settings in Experimental features shows the Telemetry section at once', async () => {
    fixture.detectChanges();
    const input = fixture.nativeElement.querySelector(
      '[data-testid="experimental-telemetry_settings-toggle"]'
    ) as HTMLInputElement;
    input.checked = true;
    input.dispatchEvent(new Event('change'));
    await fixture.whenStable();
    fixture.detectChanges();
    expect(fixture.nativeElement.querySelector('app-telemetry-section')).not.toBeNull();
  });

  it('smooth-scrolls a section into view for a matching URL fragment', () => {
    fixture.detectChanges();
    const section = fixture.nativeElement.querySelector('#section-transcription') as Element;
    expect(section).not.toBeNull();
    const spy = vi.fn();
    (section as unknown as { scrollIntoView: () => void }).scrollIntoView = spy;
    (component as unknown as { scrollToFragment(id: string): void }).scrollToFragment(
      'section-transcription'
    );
    expect(spy).toHaveBeenCalledWith({ behavior: 'smooth', block: 'start' });
  });

  it('ignores a null/empty fragment without scrolling', () => {
    fixture.detectChanges();
    const scroll = (component as unknown as { scrollToFragment(id: string | null): void })
      .scrollToFragment;
    expect(() => scroll.call(component, null)).not.toThrow();
  });

  it('schedules a retry when the target section is missing, then clears it on destroy', () => {
    vi.useFakeTimers();
    try {
      fixture.detectChanges();
      const inner = component as unknown as {
        scrollToFragment(id: string | null): void;
        scrollTimer: ReturnType<typeof setTimeout> | null;
      };
      inner.scrollToFragment('section-does-not-exist');
      expect(inner.scrollTimer).not.toBeNull();
      component.ngOnDestroy();
      expect(inner.scrollTimer).toBeNull();
      expect(() => vi.advanceTimersByTime(2000)).not.toThrow();
    } finally {
      vi.useRealTimers();
    }
  });

  it('clears a prior retry timer when scrollToFragment is re-entered', () => {
    vi.useFakeTimers();
    try {
      fixture.detectChanges();
      const inner = component as unknown as {
        scrollToFragment(id: string | null): void;
        scrollTimer: ReturnType<typeof setTimeout> | null;
      };
      inner.scrollToFragment('missing-one');
      const first = inner.scrollTimer;
      expect(first).not.toBeNull();
      inner.scrollToFragment('missing-two');
      expect(inner.scrollTimer).not.toBe(first);
    } finally {
      vi.useRealTimers();
    }
  });

  describe('terminal-minimal restyle', () => {
    it('renders the title in the 44px header band as a view-title', () => {
      fixture.detectChanges();
      const title = fixture.nativeElement.querySelector('[data-testid="settings-title"]');
      expect(title).not.toBeNull();
      expect(title.textContent).toContain('Settings');
      expect(title.classList.contains('view-title')).toBe(true);
    });

    it('renders no project button in the header', () => {
      fixture.detectChanges();
      const pill = fixture.nativeElement.querySelector('app-project-pill');
      expect(pill).toBeNull();
    });

    it('does not render the legacy Project info section (project info now lives in the project-pill tooltip)', () => {
      fixture.detectChanges();
      const section = fixture.nativeElement.querySelector(
        '[data-testid="settings-section-project"]'
      );
      expect(section).toBeNull();
    });
  });

  describe('Appearance section', () => {
    beforeEach(() => {
      const theme = TestBed.inject(ThemeService);
      theme.setTheme('crimson');
    });

    it('renders one .theme-card button per registered ThemeService theme', () => {
      fixture.detectChanges();
      const section = fixture.nativeElement.querySelector(
        '[data-testid="settings-section-appearance"]'
      );
      expect(section).not.toBeNull();
      const cards = section.querySelectorAll('button[data-theme-btn]');
      expect(cards.length).toBe(THEME_IDS.length);
      const ids = Array.from(cards).map((b) => (b as HTMLElement).getAttribute('data-theme-btn'));
      expect(ids).toEqual([...THEME_IDS]);
    });

    it('marks the card whose id matches ThemeService.theme() as active', () => {
      const theme = TestBed.inject(ThemeService);
      theme.setTheme('iris');
      fixture.changeDetectorRef.markForCheck();
      fixture.detectChanges();
      const active = fixture.nativeElement.querySelector(
        'button[data-theme-btn="iris"]'
      ) as HTMLButtonElement;
      const inactive = fixture.nativeElement.querySelector(
        'button[data-theme-btn="mint"]'
      ) as HTMLButtonElement;
      expect(active.classList.contains('active')).toBe(true);
      expect(inactive.classList.contains('active')).toBe(false);
      expect(active.getAttribute('aria-pressed')).toBe('true');
      expect(inactive.getAttribute('aria-pressed')).toBe('false');
    });

    it('clicking a card calls ThemeService.setTheme(id)', () => {
      const theme = TestBed.inject(ThemeService);
      fixture.detectChanges();
      const cyanBtn = fixture.nativeElement.querySelector(
        'button[data-theme-btn="cyan"]'
      ) as HTMLButtonElement;
      cyanBtn.click();
      expect(theme.theme()).toBe('cyan');
    });

    it('renders the heading and accent-color label', () => {
      fixture.detectChanges();
      const section = fixture.nativeElement.querySelector(
        '[data-testid="settings-section-appearance"]'
      );
      expect(section.textContent).toContain('Appearance');
      expect(section.textContent).toContain('accent color');
    });

    it('does not toggle theme when the same card is clicked twice (no-op)', () => {
      const theme = TestBed.inject(ThemeService);
      theme.setTheme('ember');
      fixture.detectChanges();
      const emberBtn = fixture.nativeElement.querySelector(
        'button[data-theme-btn="ember"]'
      ) as HTMLButtonElement;
      emberBtn.click();
      expect(theme.theme()).toBe('ember');
    });

    it('renders one MODE button per ThemeMode', () => {
      fixture.detectChanges();
      const section = fixture.nativeElement.querySelector(
        '[data-testid="settings-section-appearance"]'
      );
      const buttons = section.querySelectorAll('button[data-mode-btn]');
      expect(buttons.length).toBe(THEME_MODES.length);
      const ids = Array.from(buttons).map((b) => (b as HTMLElement).getAttribute('data-mode-btn'));
      expect(ids).toEqual([...THEME_MODES]);
    });

    it('marks the MODE button matching ThemeService.mode() as active', () => {
      const theme = TestBed.inject(ThemeService);
      theme.setMode('light');
      fixture.changeDetectorRef.markForCheck();
      fixture.detectChanges();
      const active = fixture.nativeElement.querySelector(
        'button[data-mode-btn="light"]'
      ) as HTMLButtonElement;
      const inactive = fixture.nativeElement.querySelector(
        'button[data-mode-btn="dark"]'
      ) as HTMLButtonElement;
      expect(active.getAttribute('aria-pressed')).toBe('true');
      expect(inactive.getAttribute('aria-pressed')).toBe('false');
      theme.setMode('dark');
    });

    it('clicking a MODE button calls ThemeService.setMode(id)', () => {
      const theme = TestBed.inject(ThemeService);
      fixture.detectChanges();
      const lightBtn = fixture.nativeElement.querySelector(
        'button[data-mode-btn="light"]'
      ) as HTMLButtonElement;
      lightBtn.click();
      expect(theme.mode()).toBe('light');
      theme.setMode('dark');
    });

    it('renders the MODE label above the accent grid', () => {
      fixture.detectChanges();
      const section: HTMLElement = fixture.nativeElement.querySelector(
        '[data-testid="settings-section-appearance"]'
      );
      expect(section.textContent?.toLowerCase()).toContain('mode');
      expect(section.textContent).not.toContain('Backgrounds stay dark');
    });
  });

  describe('unsaved-changes modal', () => {
    afterEach(() => {
      TestBed.inject(SettingsDirtyService).resolvePrompt('stay');
    });

    it('renders the modal with the dirty section names while a prompt is open', async () => {
      const registry = TestBed.inject(SettingsDirtyService);
      registry.register({ name: 'Telemetry', isDirty: signal(true), save: async () => {} });
      component.ngOnInit();
      await fixture.whenStable();
      const pending = registry.confirmLeave();
      fixture.changeDetectorRef.markForCheck();
      fixture.detectChanges();
      const modal = document.querySelector('[data-testid="settings-unsaved-modal"]');
      expect(modal).not.toBeNull();
      expect(document.querySelector('[data-testid="modal-body"]')?.textContent).toContain(
        'Telemetry'
      );
      expect(document.querySelector('[data-testid="unsaved-stay-btn"]')).toBeNull();
      (document.querySelector('[data-testid="unsaved-close-btn"]') as HTMLElement).click();
      await expect(pending).resolves.toBe('stay');
    });

    it('save and discard buttons resolve their choices and the close ✕ resolves stay', async () => {
      const registry = TestBed.inject(SettingsDirtyService);
      registry.register({ name: 'Security', isDirty: signal(true), save: async () => {} });
      component.ngOnInit();
      await fixture.whenStable();
      const pending = registry.confirmLeave();
      fixture.changeDetectorRef.markForCheck();
      fixture.detectChanges();
      (document.querySelector('[data-testid="unsaved-save-btn"]') as HTMLElement).click();
      await expect(pending).resolves.toBe('save');
      const pending2 = registry.confirmLeave();
      fixture.changeDetectorRef.markForCheck();
      fixture.detectChanges();
      (document.querySelector('[data-testid="unsaved-discard-btn"]') as HTMLElement).click();
      await expect(pending2).resolves.toBe('discard');
      const pending3 = registry.confirmLeave();
      fixture.changeDetectorRef.markForCheck();
      fixture.detectChanges();
      (document.querySelector('[data-testid="unsaved-close-btn"]') as HTMLElement).click();
      await expect(pending3).resolves.toBe('stay');
    });

    it('factory reset suppresses the next leave prompt', () => {
      const registry = TestBed.inject(SettingsDirtyService);
      const navigate = vi.spyOn(TestBed.inject(Router), 'navigate').mockResolvedValue(true);
      component.onResetCompleted();
      expect(registry.consumeSuppression()).toBe(true);
      expect(navigate).toHaveBeenCalledWith(['/setup'], { replaceUrl: true });
    });
  });
});

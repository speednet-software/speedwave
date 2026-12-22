import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import { Component, signal, computed } from '@angular/core';
import { ComponentFixture, TestBed } from '@angular/core/testing';
import { By } from '@angular/platform-browser';
import { Router, RouterModule } from '@angular/router';
import { ShellComponent } from './shell.component';
import { TauriService } from '../services/tauri.service';
import { ChatStateService } from '../services/chat-state.service';
import { ProjectStateService } from '../services/project-state.service';
import { SecretStoreService } from '../services/secret-store.service';
import { ThemeService } from '../services/theme.service';
import { UiStateService } from '../services/ui-state.service';
import { TabSwitcherService } from '../services/tab-switcher.service';
import { MockTauriService, MOCK_BUNDLE_RECONCILE_DONE } from '../testing/mock-tauri.service';
import { TranscriptionService } from '../services/transcription.service';
import { ModalOverlayComponent } from './modal-overlay/modal-overlay.component';
import { FeatureFlagsService } from '../services/feature-flags.service';
import { FakeFeatureFlagsService } from '../testing/fake-feature-flags.service';

/**
 * Stand-in for every routed view in the test router config below — routing to `ShellComponent`
 * itself would recreate it inside its own `<router-outlet>` on navigation (double keydown
 * listener, double side effects), so a trivial standalone component takes its place.
 */
@Component({ selector: 'app-route-stub', standalone: true, template: '' })
class RouteStubComponent {}

@Component({
  selector: 'app-open-modal-overlay-stub',
  imports: [ModalOverlayComponent],
  template: `<app-modal-overlay
    [open]="true"
    kicker="restart"
    modalTitle="Restart conversation?"
    primaryLabel="Restart"
  />`,
})
class OpenModalOverlayStubComponent {}

class FakeTabStore {
  readonly messagesFromState = (): readonly unknown[] => [];
  readonly isStreamingFromState = (): boolean => false;
  readonly sessionEnded = (): boolean => false;
}

class FakeChatState {
  private readonly _tabs = signal<ReadonlyMap<string, FakeTabStore>>(
    new Map([['t1', new FakeTabStore()]])
  );
  private readonly _activeTabId = signal('t1');
  private readonly _canOpenTab = signal(true);
  private readonly _closeRequest = signal<string | null>(null);

  readonly closeRequest = this._closeRequest.asReadonly();
  readonly tabs = this._tabs.asReadonly();
  readonly activeTabId = this._activeTabId.asReadonly();
  readonly canOpenTab = this._canOpenTab.asReadonly();

  readonly openTab = vi.fn().mockResolvedValue('new-tab-id');
  readonly requestCloseTab = vi.fn().mockResolvedValue(undefined);
  readonly confirmCloseTab = vi.fn().mockResolvedValue(undefined);
  readonly cancelCloseTab = vi.fn();
  readonly activateTab = vi.fn();

  setTabCount(n: number): void {
    const map = new Map<string, FakeTabStore>();
    for (let i = 0; i < n; i += 1) map.set(`t${i}`, new FakeTabStore());
    this._tabs.set(map);
  }
  setCanOpenTab(v: boolean): void {
    this._canOpenTab.set(v);
  }
  setCloseRequest(id: string | null): void {
    this._closeRequest.set(id);
  }
  setActiveTabId(id: string): void {
    this._activeTabId.set(id);
  }
}

class FakeTabSwitcher {
  private readonly running = signal(false);
  readonly active = this.running.asReadonly();
  readonly step = vi.fn((_direction: 1 | -1): boolean => {
    this.running.set(true);
    return true;
  });
  readonly commit = vi.fn(() => this.running.set(false));
  readonly cancel = vi.fn(() => this.running.set(false));
}

describe('ShellComponent', () => {
  let component: ShellComponent;
  let fixture: ComponentFixture<ShellComponent>;
  let mockTauri: MockTauriService;
  let projectState: ProjectStateService;
  let chatState: FakeChatState;
  let tabSwitcher: FakeTabSwitcher;
  let flags: FakeFeatureFlagsService;
  const recordingSessionId = signal<string | null>(null);

  beforeEach(async () => {
    recordingSessionId.set(null);
    mockTauri = new MockTauriService();
    chatState = new FakeChatState();
    tabSwitcher = new FakeTabSwitcher();
    flags = new FakeFeatureFlagsService();
    mockTauri.invokeHandler = async (cmd: string) => {
      if (cmd === 'list_projects')
        return { projects: [{ name: 'test', dir: '/tmp/test' }], active_project: 'test' };
      if (cmd === 'get_bundle_reconcile_state') return MOCK_BUNDLE_RECONCILE_DONE;
      if (cmd === 'run_system_check') return undefined;
      if (cmd === 'check_containers_running') return true;
      if (cmd === 'start_containers') return undefined;
      if (cmd === 'get_auth_status')
        return { api_key_configured: false, oauth_authenticated: true };
      return undefined;
    };

    await TestBed.configureTestingModule({
      imports: [
        ShellComponent,
        RouteStubComponent,
        OpenModalOverlayStubComponent,
        RouterModule.forRoot([
          { path: 'chat', component: RouteStubComponent },
          { path: 'integrations', component: RouteStubComponent },
          { path: 'plugins', component: RouteStubComponent },
          { path: 'settings', component: RouteStubComponent },
          { path: 'logs', component: RouteStubComponent },
        ]),
      ],
      providers: [
        { provide: TauriService, useValue: mockTauri },
        { provide: ChatStateService, useValue: chatState },
        { provide: TabSwitcherService, useValue: tabSwitcher },
        { provide: FeatureFlagsService, useValue: flags },
        {
          provide: TranscriptionService,
          useValue: {
            recordingSessionId: recordingSessionId.asReadonly(),
            recording: computed(() => recordingSessionId() !== null),
            captureOpen: computed(() => recordingSessionId() !== null),
          },
        },
      ],
    }).compileComponents();

    fixture = TestBed.createComponent(ShellComponent);
    component = fixture.componentInstance;
    projectState = TestBed.inject(ProjectStateService);
    const ui = TestBed.inject(UiStateService);
    ui.closeSidebar();
    ui.closeMemory();
    fixture.detectChanges();
  });

  it('should create', () => {
    expect(component).toBeTruthy();
  });

  it('routes a clicked notification to its chat tab until destroyed', async () => {
    await vi.waitFor(() =>
      expect(mockTauri.listenHandlers['notification_activated']).toBeDefined()
    );
    projectState.activeProject.set('test');

    mockTauri.dispatchEvent('notification_activated', { project: 'test', tab_id: 't1' });

    await vi.waitFor(() => expect(chatState.activateTab).toHaveBeenCalledWith('t1'));
    expect(TestBed.inject(Router).url).toBe('/chat');
    fixture.destroy();
    expect(mockTauri.listenHandlers['notification_activated']).toBeUndefined();
  });

  it('should render update-notification', () => {
    const el = fixture.nativeElement.querySelector('app-update-notification');
    expect(el).toBeTruthy();
  });

  it('should render project-switcher', () => {
    const el = fixture.nativeElement.querySelector('app-project-switcher');
    expect(el).toBeTruthy();
  });

  it('should render router-outlet', () => {
    const el = fixture.nativeElement.querySelector('router-outlet');
    expect(el).toBeTruthy();
  });

  it('renders the secret store notice and dialog hosts', () => {
    expect(fixture.nativeElement.querySelector('app-secret-store-notice')).toBeTruthy();
    expect(fixture.nativeElement.querySelector('app-secret-store-dialog')).toBeTruthy();
    expect(fixture.nativeElement.querySelector('[data-testid="secret-store-dialog"]')).toBeNull();
  });

  it('blocks with the recovery dialog when the secret store key is missing', async () => {
    const previous = mockTauri.invokeHandler;
    mockTauri.invokeHandler = async (cmd, args) =>
      cmd === 'get_secret_store_status'
        ? {
            state: 'keyMissing',
            integrations: [{ project: 'test', service: 'slack' }],
            unreadable: [],
            migrationNotices: [],
          }
        : previous(cmd, args);

    await TestBed.inject(SecretStoreService).refresh();
    fixture.detectChanges();

    const dialog = fixture.nativeElement.querySelector('[data-testid="secret-store-dialog"]');
    expect(dialog).not.toBeNull();
    expect(dialog.textContent).toContain('test: slack');
  });

  it('re-reads the secret store status when the active project changes', async () => {
    let reads = 0;
    const previous = mockTauri.invokeHandler;
    mockTauri.invokeHandler = async (cmd, args) => {
      if (cmd === 'get_secret_store_status') reads += 1;
      return previous(cmd, args);
    };
    projectState.activeProject.set('first');
    fixture.detectChanges();
    await vi.waitFor(() => expect(reads).toBeGreaterThan(0));
    const before = reads;

    projectState.activeProject.set('second');
    fixture.detectChanges();

    await vi.waitFor(() => expect(reads).toBeGreaterThan(before));
  });

  it('shows loading overlay by default', () => {
    const overlay = fixture.nativeElement.querySelector('[data-testid="blocking-overlay"]');
    expect(overlay).not.toBeNull();
    expect(overlay.textContent).toContain('Loading...');
  });

  it('shows blocking-overlay with switching message on project switch', async () => {
    await component.ngOnInit();
    mockTauri.dispatchEvent('project_switch_started', { project: 'new' });
    component['cdr'].markForCheck();
    fixture.detectChanges();

    const overlay = fixture.nativeElement.querySelector('[data-testid="blocking-overlay"]');
    expect(overlay).not.toBeNull();
    expect(overlay.textContent).toContain('Switching project...');
  });

  it('shows rebuilding overlay when reconcile in progress', async () => {
    await component.ngOnInit();
    await fixture.whenStable();
    projectState.status.set('rebuilding');
    component['cdr'].markForCheck();
    fixture.detectChanges();

    const overlay = fixture.nativeElement.querySelector('[data-testid="blocking-overlay"]');
    expect(overlay).not.toBeNull();
    expect(overlay.textContent).toContain('Rebuilding container images...');
  });

  it('shows checking overlay when containers checking', async () => {
    await component.ngOnInit();
    projectState.status.set('checking');
    component['cdr'].markForCheck();
    fixture.detectChanges();

    const overlay = fixture.nativeElement.querySelector('[data-testid="blocking-overlay"]');
    expect(overlay).not.toBeNull();
    expect(overlay.textContent).toContain('Checking containers...');
  });

  it('shows starting overlay when containers starting', async () => {
    await component.ngOnInit();
    projectState.status.set('starting');
    component['cdr'].markForCheck();
    fixture.detectChanges();

    const overlay = fixture.nativeElement.querySelector('[data-testid="blocking-overlay"]');
    expect(overlay).not.toBeNull();
    expect(overlay.textContent).toContain('Starting containers...');
  });

  it('shows error banner with retry on failure', async () => {
    await component.ngOnInit();
    mockTauri.dispatchEvent('project_switch_failed', { project: null, error: 'Switch failed' });
    component['cdr'].markForCheck();
    fixture.detectChanges();

    const banner = fixture.nativeElement.querySelector('[data-testid="blocking-error"]');
    expect(banner).not.toBeNull();
    expect(banner.textContent).toContain('Switch failed');
    expect(banner.querySelector('button')).not.toBeNull();
  });

  it('hides overlay when ready', async () => {
    await component.ngOnInit();
    await fixture.whenStable();
    projectState.status.set('ready');
    component['cdr'].markForCheck();
    fixture.detectChanges();

    expect(fixture.nativeElement.querySelector('[data-testid="blocking-overlay"]')).toBeNull();
    expect(fixture.nativeElement.querySelector('[data-testid="blocking-error"]')).toBeNull();
  });

  it('does not overlay no_provider (chat renders its own choose-provider surface)', async () => {
    await component.ngOnInit();
    await fixture.whenStable();
    projectState.status.set('no_provider');
    component['cdr'].markForCheck();
    fixture.detectChanges();

    expect(fixture.nativeElement.querySelector('[data-testid="blocking-overlay"]')).toBeNull();
  });

  it('statusMessage returns the no-provider copy', () => {
    projectState.status.set('no_provider');
    expect(component.statusMessage).toBe('No LLM provider selected.');
  });

  it('cleans up subscription on destroy', async () => {
    await projectState.init();
    await fixture.whenStable();

    expect((component as unknown as { unsubscribe: unknown })['unsubscribe']).not.toBeNull();

    component.ngOnDestroy();

    mockTauri.dispatchEvent('project_switch_started', { project: 'other' });
    expect(component).toBeTruthy();
  });

  it('dismiss calls projectState.dismissError', async () => {
    const spy = vi.spyOn(projectState, 'dismissError').mockResolvedValue();
    await component.dismiss();
    expect(spy).toHaveBeenCalled();
    spy.mockRestore();
  });

  it('retry delegates to projectState.retry', async () => {
    const spy = vi.spyOn(projectState, 'retry').mockResolvedValue();
    component.retry();
    expect(spy).toHaveBeenCalled();
    spy.mockRestore();
  });

  it('shows fullscreen blocking overlay on check_failed', async () => {
    await component.ngOnInit();
    await fixture.whenStable();
    projectState.status.set('check_failed');
    projectState.error = 'WSL2 is not available';
    component['cdr'].markForCheck();
    fixture.detectChanges();

    const overlay = fixture.nativeElement.querySelector('[data-testid="blocking-check-failed"]');
    expect(overlay).not.toBeNull();
    expect(overlay.textContent).toContain('System Check Failed');
    expect(overlay.textContent).toContain('WSL2 is not available');
  });

  it('check_failed overlay shows only Retry button, no Dismiss', async () => {
    await component.ngOnInit();
    await fixture.whenStable();
    projectState.status.set('check_failed');
    projectState.error = 'prereq failure';
    component['cdr'].markForCheck();
    fixture.detectChanges();

    const overlay = fixture.nativeElement.querySelector('[data-testid="blocking-check-failed"]');
    const buttons = Array.from(overlay.querySelectorAll('button')) as HTMLButtonElement[];
    expect(buttons).toHaveLength(1);
    expect(buttons[0].textContent?.trim()).toBe('Retry');
  });

  it('check_failed Retry button calls ensureContainersRunning', async () => {
    const spy = vi.spyOn(projectState, 'ensureContainersRunning').mockResolvedValue();
    component.retryCheck();
    expect(spy).toHaveBeenCalled();
    spy.mockRestore();
  });

  it('shows spinner with system check message during system_check', async () => {
    await component.ngOnInit();
    await fixture.whenStable();
    projectState.status.set('system_check');
    component['cdr'].markForCheck();
    fixture.detectChanges();

    const overlay = fixture.nativeElement.querySelector('[data-testid="blocking-overlay"]');
    expect(overlay).not.toBeNull();
    expect(overlay.textContent).toContain('Running system checks...');
  });

  it('does not show blocking overlay when auth_required', async () => {
    await component.ngOnInit();
    projectState.status.set('auth_required');
    component['cdr'].markForCheck();
    fixture.detectChanges();

    expect(fixture.nativeElement.querySelector('[data-testid="blocking-overlay"]')).toBeNull();
    expect(
      fixture.nativeElement.querySelector('[data-testid="blocking-auth-required"]')
    ).toBeNull();
  });

  it('keeps the Chat nav link visible when status is auth_required', async () => {
    await component.ngOnInit();
    projectState.status.set('auth_required');
    component['cdr'].markForCheck();
    fixture.detectChanges();

    const nav = fixture.nativeElement.querySelector('[data-testid="nav-rail"]');
    const links = Array.from(nav.querySelectorAll('a[data-testid^="nav-"]')) as HTMLAnchorElement[];
    const ids = links.map((a) => a.getAttribute('data-testid'));
    expect(ids).toEqual([
      'nav-chat',
      'nav-integrations',
      'nav-plugins',
      'nav-meeting-transcription',
      'nav-usage',
      'nav-settings',
      'nav-logs',
    ]);
  });

  it('shows Chat nav link when status is ready', async () => {
    await component.ngOnInit();
    await fixture.whenStable();
    projectState.status.set('ready');
    component['cdr'].markForCheck();
    fixture.detectChanges();

    const nav = fixture.nativeElement.querySelector('[data-testid="nav-rail"]');
    const links = Array.from(nav.querySelectorAll('a[data-testid^="nav-"]')) as HTMLAnchorElement[];
    const ids = links.map((a) => a.getAttribute('data-testid'));
    expect(ids).toEqual([
      'nav-chat',
      'nav-integrations',
      'nav-plugins',
      'nav-meeting-transcription',
      'nav-usage',
      'nav-settings',
      'nav-logs',
    ]);
  });

  it('shows Chat nav link when status is error', async () => {
    await component.ngOnInit();
    await fixture.whenStable();
    projectState.status.set('error');
    projectState.error = 'something failed';
    component['cdr'].markForCheck();
    fixture.detectChanges();

    expect(fixture.nativeElement.querySelector('[data-testid="nav-chat"]')).not.toBeNull();
  });

  it('lists the meeting-transcription nav entry between Plugins and Usage', () => {
    fixture.detectChanges();

    const nav = fixture.nativeElement.querySelector('[data-testid="nav-rail"]');
    const ids = Array.from(nav.querySelectorAll('a[data-testid^="nav-"]')).map((a) =>
      (a as HTMLAnchorElement).getAttribute('data-testid')
    );
    expect(ids).toEqual([
      'nav-chat',
      'nav-integrations',
      'nav-plugins',
      'nav-meeting-transcription',
      'nav-usage',
      'nav-settings',
      'nav-logs',
    ]);
  });

  it('lists the Browser nav entry after LLM usage only while the browser flag is on', () => {
    const navIds = (): (string | null)[] => {
      const nav = fixture.nativeElement.querySelector('[data-testid="nav-rail"]');
      return Array.from(nav.querySelectorAll('a[data-testid^="nav-"]')).map((a) =>
        (a as HTMLAnchorElement).getAttribute('data-testid')
      );
    };
    fixture.detectChanges();
    expect(navIds()).not.toContain('nav-browser');

    flags.setFlag('browser', true);
    fixture.detectChanges();
    expect(navIds()).toEqual([
      'nav-chat',
      'nav-integrations',
      'nav-plugins',
      'nav-meeting-transcription',
      'nav-usage',
      'nav-browser',
      'nav-settings',
      'nav-logs',
    ]);
    expect(component.visibleEntries().find((e) => e.id === 'browser')).toMatchObject({
      label: 'Browser',
      route: '/browser',
      shortcut: '⌘6',
    });

    flags.setFlag('browser', false);
    fixture.detectChanges();
    expect(navIds()).not.toContain('nav-browser');
  });

  describe('recording indicator', () => {
    const DOT = '[data-testid="nav-recording-dot-meeting-transcription"]';
    const SESSION = 'a1b2c3d4-e5f6-4a7b-8c9d-0e1f2a3b4c5d';

    function startRecording(): void {
      recordingSessionId.set(SESSION);
      fixture.detectChanges();
    }

    it('has no dot while recordingSessionId is null', () => {
      expect(fixture.nativeElement.querySelector(DOT)).toBeNull();
    });

    it('shows the dot when recordingSessionId is set and drops it when it clears', () => {
      startRecording();
      expect(fixture.nativeElement.querySelector(DOT)).not.toBeNull();

      recordingSessionId.set(null);
      fixture.detectChanges();
      expect(fixture.nativeElement.querySelector(DOT)).toBeNull();
    });

    it('stays visible after navigating away from the transcription tab', async () => {
      startRecording();

      const router = TestBed.inject(Router);
      await router.navigate(['/settings']);
      fixture.detectChanges();

      expect(component.activeViewId()).toBe('settings');
      expect(fixture.nativeElement.querySelector(DOT)).not.toBeNull();
    });

    it('names the recording state on the entry so it is not colour-only', () => {
      startRecording();

      const entry = fixture.nativeElement.querySelector(
        '[data-testid="nav-meeting-transcription"]'
      );
      expect(entry.getAttribute('aria-label')).toBe('Meeting transcription (recording)');
    });

    it('marks no other entry as recording', () => {
      startRecording();

      const dots = fixture.nativeElement.querySelectorAll('[data-testid^="nav-recording-dot-"]');
      expect(dots.length).toBe(1);
    });
  });

  describe('close tab confirmation', () => {
    function q(sel: string): HTMLElement | null {
      return document.querySelector(sel) as HTMLElement | null;
    }

    function openRequest(id: string | null): void {
      chatState.setCloseRequest(id);
      component['cdr'].markForCheck();
      fixture.detectChanges();
    }

    it('shows no modal without a pending close request', () => {
      openRequest(null);

      expect(q('[data-testid="close-tab-confirm-overlay"]')).toBeNull();
    });

    it('shows the modal with the agent-still-working text for a pending close request', () => {
      openRequest('t1');

      const overlay = q('[data-testid="close-tab-confirm-overlay"]');
      expect(overlay).not.toBeNull();
      expect(overlay!.textContent).toContain('close tab');
      expect(overlay!.textContent).toContain('Close tab?');
      expect(overlay!.textContent).toContain(
        'The agent is still working. Closing the tab stops it.'
      );
    });

    it('confirms the close through the Close tab button', () => {
      openRequest('t1');

      (q('[data-testid="close-tab-confirm-close"]') as HTMLButtonElement).click();

      expect(chatState.confirmCloseTab).toHaveBeenCalledTimes(1);
      expect(chatState.cancelCloseTab).not.toHaveBeenCalled();
    });

    it('cancels through the Cancel button', () => {
      openRequest('t1');

      (q('[data-testid="close-tab-confirm-cancel"]') as HTMLButtonElement).click();

      expect(chatState.cancelCloseTab).toHaveBeenCalledTimes(1);
      expect(chatState.confirmCloseTab).not.toHaveBeenCalled();
    });

    it('cancels when the modal is dismissed by Escape or a backdrop click', () => {
      openRequest('t1');

      fixture.debugElement
        .query(By.directive(ModalOverlayComponent))
        .componentInstance.closed.emit();

      expect(chatState.cancelCloseTab).toHaveBeenCalledTimes(1);
      expect(chatState.confirmCloseTab).not.toHaveBeenCalled();
    });
  });

  describe('restart overlay', () => {
    function q(sel: string): HTMLElement | null {
      return document.querySelector(sel) as HTMLElement | null;
    }

    beforeEach(async () => {
      await component.ngOnInit();
      await fixture.whenStable();
      projectState.status.set('ready');
      component['cdr'].markForCheck();
      fixture.detectChanges();
    });

    it('shows overlay when needsRestart is true and status is ready', () => {
      projectState.needsRestart = true;
      component['cdr'].markForCheck();
      fixture.detectChanges();

      const overlay = q('[data-testid="restart-overlay"]');
      expect(overlay).not.toBeNull();
      expect(overlay!.textContent).toContain('restart required');
      expect(overlay!.textContent).toContain('Container config changed');
    });

    it('shows overlay when needsRestart is true and status is auth_required', () => {
      projectState.status.set('auth_required');
      projectState.needsRestart = true;
      component['cdr'].markForCheck();
      fixture.detectChanges();

      const overlay = q('[data-testid="restart-overlay"]');
      expect(overlay).not.toBeNull();
      expect(overlay!.textContent).toContain('restart required');
    });

    it('hides overlay when needsRestart is false', () => {
      projectState.needsRestart = false;
      component['cdr'].markForCheck();
      fixture.detectChanges();

      expect(q('[data-testid="restart-overlay"]')).toBeNull();
    });

    it('hides overlay during blocking states', () => {
      projectState.needsRestart = true;
      for (const status of [
        'loading',
        'switching',
        'rebuilding',
        'check_failed',
        'system_check',
        'checking',
        'starting',
      ] as const) {
        projectState.status.set(status);
        component['cdr'].markForCheck();
        fixture.detectChanges();

        expect(
          q('[data-testid="restart-overlay"]'),
          `overlay should be hidden for status=${status}`
        ).toBeNull();
      }
    });

    it('hides overlay when status is error', () => {
      projectState.needsRestart = true;
      projectState.status.set('error');
      component['cdr'].markForCheck();
      fixture.detectChanges();

      expect(q('[data-testid="restart-overlay"]')).toBeNull();
    });

    it('Restart Now button restarts the active project through projectState.restartContainers', () => {
      projectState.activeProject.set('test');
      projectState.needsRestart = true;
      component['cdr'].markForCheck();
      fixture.detectChanges();

      const spy = vi.spyOn(projectState, 'restartContainers').mockResolvedValue('restarted');
      const btn = q('[data-testid="restart-now-btn"]') as HTMLButtonElement;
      btn.click();

      expect(spy).toHaveBeenCalledWith('test');
      spy.mockRestore();
    });

    it('Later button calls projectState.dismissRestart', () => {
      projectState.needsRestart = true;
      component['cdr'].markForCheck();
      fixture.detectChanges();

      const spy = vi.spyOn(projectState, 'dismissRestart');
      const btn = q('[data-testid="restart-later-btn"]') as HTMLButtonElement;
      btn.click();

      expect(spy).toHaveBeenCalled();
      spy.mockRestore();
    });

    it('shows spinner during restarting', () => {
      projectState.needsRestart = true;
      projectState.restarting = true;
      component['cdr'].markForCheck();
      fixture.detectChanges();

      const overlay = fixture.nativeElement.querySelector('[data-testid="restart-overlay"]');
      expect(overlay).not.toBeNull();
      expect(overlay.textContent).toContain('Restarting containers...');
      expect(overlay.textContent).toContain('This may take a while');
      expect(overlay.textContent).not.toContain('restart required');
      expect(q('[data-testid="restart-now-btn"]')).toBeNull();
      expect(q('[data-testid="restart-later-btn"]')).toBeNull();
    });

    it('shows spinner for a restart nothing asked the user to confirm', () => {
      projectState.needsRestart = false;
      projectState.restarting = true;
      component['cdr'].markForCheck();
      fixture.detectChanges();

      const overlay = q('[data-testid="restart-overlay"]');
      expect(overlay).not.toBeNull();
      expect(overlay!.textContent).toContain('Restarting containers...');
      expect(q('[data-testid="restart-now-btn"]')).toBeNull();
    });

    it('shows error when restartError is set', () => {
      projectState.needsRestart = true;
      projectState.restartError = 'compose failed';
      component['cdr'].markForCheck();
      fixture.detectChanges();

      const errorEl = q('[data-testid="restart-error"]');
      expect(errorEl).not.toBeNull();
      expect(errorEl!.textContent).toContain('compose failed');
    });

    it('Restart Now is visible when restartError is set for retry', () => {
      projectState.needsRestart = true;
      projectState.restartError = 'compose failed';
      component['cdr'].markForCheck();
      fixture.detectChanges();

      const btn = q('[data-testid="restart-now-btn"]') as HTMLButtonElement | null;
      expect(btn).not.toBeNull();

      const spy = vi.spyOn(projectState, 'restartContainers').mockResolvedValue('restarted');
      btn!.click();
      expect(spy).toHaveBeenCalled();
      spy.mockRestore();
    });

    it('overlay persists across route changes', async () => {
      projectState.needsRestart = true;
      component['cdr'].markForCheck();
      fixture.detectChanges();

      expect(q('[data-testid="restart-overlay"]')).not.toBeNull();

      const router = TestBed.inject(Router);
      await router.navigate(['/settings']);
      fixture.detectChanges();

      expect(q('[data-testid="restart-overlay"]')).not.toBeNull();
    });
  });

  describe('Cmd+B / Ctrl+B keyboard shortcut', () => {
    it('toggles the conversations sidebar on Cmd+B', () => {
      const ui = TestBed.inject(UiStateService);
      expect(ui.sidebarOpen()).toBe(false);

      document.dispatchEvent(new KeyboardEvent('keydown', { key: 'b', metaKey: true }));

      expect(ui.sidebarOpen()).toBe(true);
    });

    it('toggles the conversations sidebar on Ctrl+B', () => {
      const ui = TestBed.inject(UiStateService);
      expect(ui.sidebarOpen()).toBe(false);

      document.dispatchEvent(new KeyboardEvent('keydown', { key: 'B', ctrlKey: true }));

      expect(ui.sidebarOpen()).toBe(true);
    });

    it('flips the sidebar back closed on a second Cmd+B', () => {
      const ui = TestBed.inject(UiStateService);
      document.dispatchEvent(new KeyboardEvent('keydown', { key: 'b', metaKey: true }));
      document.dispatchEvent(new KeyboardEvent('keydown', { key: 'b', metaKey: true }));

      expect(ui.sidebarOpen()).toBe(false);
    });

    it('ignores plain `b` keypress without modifier', () => {
      const ui = TestBed.inject(UiStateService);
      document.dispatchEvent(new KeyboardEvent('keydown', { key: 'b' }));
      expect(ui.sidebarOpen()).toBe(false);
    });

    it('ignores Cmd+other keys', () => {
      const ui = TestBed.inject(UiStateService);
      document.dispatchEvent(new KeyboardEvent('keydown', { key: 'a', metaKey: true }));
      expect(ui.sidebarOpen()).toBe(false);
    });

    it('does not fire after the component is destroyed', () => {
      const ui = TestBed.inject(UiStateService);
      fixture.destroy();
      document.dispatchEvent(new KeyboardEvent('keydown', { key: 'b', metaKey: true }));
      expect(ui.sidebarOpen()).toBe(false);
    });

    it('does not cycle the accent theme on Cmd+T (theme cycling was removed)', () => {
      const theme = TestBed.inject(ThemeService);
      const before = theme.theme();
      document.dispatchEvent(new KeyboardEvent('keydown', { key: 't', metaKey: true }));
      expect(theme.theme()).toBe(before);
    });
  });

  describe('Cmd+4 meeting-transcription shortcut', () => {
    function pressCmd4(): void {
      document.dispatchEvent(new KeyboardEvent('keydown', { key: '4', metaKey: true }));
    }

    it('navigates to the meeting-transcription view', () => {
      const nav = vi.spyOn(TestBed.inject(Router), 'navigateByUrl').mockResolvedValue(true);
      pressCmd4();
      expect(nav).toHaveBeenCalledTimes(1);
      expect(nav).toHaveBeenCalledWith('/meeting-transcription');
    });
  });

  describe('Cmd+6 / Ctrl+6 browser shortcut', () => {
    function press6(init: KeyboardEventInit): KeyboardEvent {
      const event = new KeyboardEvent('keydown', { key: '6', cancelable: true, ...init });
      document.dispatchEvent(event);
      return event;
    }

    it('opens /browser on Cmd+6 and Ctrl+6 while the browser flag is on', () => {
      flags.setFlag('browser', true);
      const nav = vi.spyOn(TestBed.inject(Router), 'navigateByUrl').mockResolvedValue(true);
      expect(press6({ metaKey: true }).defaultPrevented).toBe(true);
      expect(press6({ ctrlKey: true }).defaultPrevented).toBe(true);
      expect(nav).toHaveBeenCalledTimes(2);
      expect(nav).toHaveBeenNthCalledWith(1, '/browser');
      expect(nav).toHaveBeenNthCalledWith(2, '/browser');
    });

    it('is inert while the browser flag is off and leaves the key to the webview', () => {
      const nav = vi.spyOn(TestBed.inject(Router), 'navigateByUrl').mockResolvedValue(true);
      expect(press6({ metaKey: true }).defaultPrevented).toBe(false);
      expect(nav).not.toHaveBeenCalled();
    });

    it('ignores a plain `6` keypress', () => {
      flags.setFlag('browser', true);
      const nav = vi.spyOn(TestBed.inject(Router), 'navigateByUrl').mockResolvedValue(true);
      press6({});
      expect(nav).not.toHaveBeenCalled();
    });
  });

  describe('Cmd+T / Ctrl+T open-tab shortcut', () => {
    function pressCmdT(): KeyboardEvent {
      const event = new KeyboardEvent('keydown', { key: 't', metaKey: true, cancelable: true });
      document.dispatchEvent(event);
      return event;
    }

    it('opens a new tab under the cap', () => {
      pressCmdT();
      expect(chatState.openTab).toHaveBeenCalled();
    });

    it('is inert at the tab cap, and never prevents the default browser action', () => {
      chatState.setCanOpenTab(false);
      const event = pressCmdT();
      expect(chatState.openTab).not.toHaveBeenCalled();
      expect(event.defaultPrevented).toBe(false);
    });
  });

  describe('Cmd+N / Ctrl+N open-tab shortcut', () => {
    function pressCmdN(): KeyboardEvent {
      const event = new KeyboardEvent('keydown', { key: 'n', metaKey: true, cancelable: true });
      document.dispatchEvent(event);
      return event;
    }

    it('opens a new tab under the cap, same guard as ⌘T', () => {
      pressCmdN();
      expect(chatState.openTab).toHaveBeenCalled();
    });

    it('is inert at the tab cap, and never prevents the default browser action', () => {
      chatState.setCanOpenTab(false);
      const event = pressCmdN();
      expect(chatState.openTab).not.toHaveBeenCalled();
      expect(event.defaultPrevented).toBe(false);
    });

    it('leaves ⌘T working too — two shortcuts, one action', () => {
      pressCmdN();
      document.dispatchEvent(new KeyboardEvent('keydown', { key: 't', metaKey: true }));
      expect(chatState.openTab).toHaveBeenCalledTimes(2);
    });
  });

  describe('Cmd+R / Ctrl+R restart-conversation shortcut', () => {
    function pressCmdR(): KeyboardEvent {
      const event = new KeyboardEvent('keydown', { key: 'r', metaKey: true, cancelable: true });
      document.dispatchEvent(event);
      return event;
    }

    it('requests a restart when the chat route is active and the project is ready — same gate as the header plus', async () => {
      const router = TestBed.inject(Router);
      await router.navigate(['/chat']);
      projectState.status.set('ready');
      fixture.detectChanges();
      const ui = TestBed.inject(UiStateService);
      const before = ui.restartRequested();

      const event = pressCmdR();

      expect(ui.restartRequested()).toBe(before + 1);
      expect(event.defaultPrevented).toBe(true);
    });

    it('is inert off the chat route (the header plus is not rendered there either)', async () => {
      const router = TestBed.inject(Router);
      await router.navigate(['/settings']);
      projectState.status.set('ready');
      fixture.detectChanges();
      const ui = TestBed.inject(UiStateService);
      const before = ui.restartRequested();

      const event = pressCmdR();

      expect(ui.restartRequested()).toBe(before);
      expect(event.defaultPrevented).toBe(false);
    });

    it('is inert while the project is not ready (compact header, no plus rendered), and never prevents the default — lets WebView2 reload win', async () => {
      const router = TestBed.inject(Router);
      await router.navigate(['/chat']);
      projectState.status.set('auth_required');
      fixture.detectChanges();
      const ui = TestBed.inject(UiStateService);
      const before = ui.restartRequested();

      const event = pressCmdR();

      expect(ui.restartRequested()).toBe(before);
      expect(event.defaultPrevented).toBe(false);
    });

    it('ignores plain `r` keypress without a modifier', () => {
      const ui = TestBed.inject(UiStateService);
      const before = ui.restartRequested();
      document.dispatchEvent(new KeyboardEvent('keydown', { key: 'r' }));
      expect(ui.restartRequested()).toBe(before);
    });

    it('does not fire after the component is destroyed', async () => {
      const router = TestBed.inject(Router);
      await router.navigate(['/chat']);
      projectState.status.set('ready');
      fixture.detectChanges();
      const ui = TestBed.inject(UiStateService);
      const before = ui.restartRequested();

      fixture.destroy();
      pressCmdR();

      expect(ui.restartRequested()).toBe(before);
    });
  });

  describe('Cmd+F / Ctrl+F find-in-chat shortcut', () => {
    function pressCmdF(ctrl = false): KeyboardEvent {
      const event = new KeyboardEvent('keydown', {
        key: 'f',
        metaKey: !ctrl,
        ctrlKey: ctrl,
        cancelable: true,
      });
      document.dispatchEvent(event);
      return event;
    }

    it('asks the chat to open its find bar on the chat route with a ready project, and eats the key', async () => {
      const router = TestBed.inject(Router);
      await router.navigate(['/chat']);
      projectState.status.set('ready');
      fixture.detectChanges();
      const ui = TestBed.inject(UiStateService);
      const before = ui.findRequested();

      const event = pressCmdF();

      expect(ui.findRequested()).toBe(before + 1);
      expect(event.defaultPrevented).toBe(true);
    });

    it('takes Ctrl+F the same way, for Windows', async () => {
      const router = TestBed.inject(Router);
      await router.navigate(['/chat']);
      projectState.status.set('ready');
      fixture.detectChanges();
      const ui = TestBed.inject(UiStateService);
      const before = ui.findRequested();

      pressCmdF(true);

      expect(ui.findRequested()).toBe(before + 1);
    });

    it('is inert off the chat route and leaves the key to the webview', async () => {
      const router = TestBed.inject(Router);
      await router.navigate(['/settings']);
      projectState.status.set('ready');
      fixture.detectChanges();
      const ui = TestBed.inject(UiStateService);
      const before = ui.findRequested();

      const event = pressCmdF();

      expect(ui.findRequested()).toBe(before);
      expect(event.defaultPrevented).toBe(false);
    });

    it('is inert while the project is not ready (no message list rendered)', async () => {
      const router = TestBed.inject(Router);
      await router.navigate(['/chat']);
      projectState.status.set('auth_required');
      fixture.detectChanges();
      const ui = TestBed.inject(UiStateService);
      const before = ui.findRequested();

      const event = pressCmdF();

      expect(ui.findRequested()).toBe(before);
      expect(event.defaultPrevented).toBe(false);
    });

    it('ignores a plain `f` keypress', () => {
      const ui = TestBed.inject(UiStateService);
      const before = ui.findRequested();
      document.dispatchEvent(new KeyboardEvent('keydown', { key: 'f' }));
      expect(ui.findRequested()).toBe(before);
    });
  });

  describe('Cmd+W / Ctrl+W close-tab shortcut', () => {
    function pressCmdW(): KeyboardEvent {
      const event = new KeyboardEvent('keydown', { key: 'w', metaKey: true, cancelable: true });
      document.dispatchEvent(event);
      return event;
    }

    it('asks to close the active tab when more than one tab is open', () => {
      chatState.setTabCount(2);
      chatState.setActiveTabId('t1');
      const event = pressCmdW();
      expect(chatState.requestCloseTab).toHaveBeenCalledWith('t1');
      expect(event.defaultPrevented).toBe(true);
    });

    it('swallows the shortcut while the close confirmation is open', () => {
      chatState.setTabCount(2);
      chatState.setActiveTabId('t1');
      chatState.setCloseRequest('t1');
      const event = pressCmdW();
      expect(chatState.requestCloseTab).not.toHaveBeenCalled();
      expect(event.defaultPrevented).toBe(true);
    });

    it('never closes the last remaining tab, and never prevents the default browser/native close', () => {
      const event = pressCmdW();
      expect(chatState.requestCloseTab).not.toHaveBeenCalled();
      expect(event.defaultPrevented).toBe(false);
    });
  });

  describe('Ctrl+Tab tab switcher', () => {
    afterEach(() => {
      document.querySelectorAll('[data-testid="spec-modal"]').forEach((el) => el.remove());
    });

    function press(init: KeyboardEventInit, type: 'keydown' | 'keyup' = 'keydown'): KeyboardEvent {
      const event = new KeyboardEvent(type, { cancelable: true, ...init });
      document.dispatchEvent(event);
      return event;
    }

    function pressOn(target: HTMLElement, init: KeyboardEventInit): KeyboardEvent {
      const event = new KeyboardEvent('keydown', { bubbles: true, cancelable: true, ...init });
      target.dispatchEvent(event);
      return event;
    }

    async function onChat(): Promise<void> {
      await TestBed.inject(Router).navigate(['/chat']);
      projectState.status.set('ready');
      chatState.setTabCount(3);
      fixture.detectChanges();
    }

    it('starts a switch on Ctrl+Tab and on Ctrl+Shift+Tab in the chat view, and eats the key', async () => {
      await onChat();

      const event = press({ key: 'Tab', ctrlKey: true });
      expect(tabSwitcher.step).toHaveBeenCalledWith(1);
      expect(event.defaultPrevented).toBe(true);

      press({ key: 'Control' }, 'keyup');
      press({ key: 'Tab', ctrlKey: true, shiftKey: true });
      expect(tabSwitcher.step).toHaveBeenLastCalledWith(-1);
    });

    it('moves the highlight on every Tab while Ctrl is held and switches once Ctrl is released', async () => {
      await onChat();

      press({ key: 'Tab', ctrlKey: true });
      press({ key: 'Control', ctrlKey: true });
      press({ key: 'Tab', ctrlKey: true });
      press({ key: 'Shift', ctrlKey: true, shiftKey: true });
      press({ key: 'Tab', ctrlKey: true, shiftKey: true });
      expect(tabSwitcher.step.mock.calls).toEqual([[1], [1], [-1]]);
      expect(tabSwitcher.commit).not.toHaveBeenCalled();

      press({ key: 'Control' }, 'keyup');
      expect(tabSwitcher.commit).toHaveBeenCalledTimes(1);
    });

    it('takes every other key while Ctrl is held, so Ctrl+W closes no tab mid-switch', async () => {
      await onChat();
      press({ key: 'Tab', ctrlKey: true });

      const event = press({ key: 'w', ctrlKey: true });

      expect(event.defaultPrevented).toBe(true);
      expect(chatState.requestCloseTab).not.toHaveBeenCalled();
    });

    it('cancels on Escape before the focused field or the chat sees it', async () => {
      await onChat();
      press({ key: 'Tab', ctrlKey: true });
      const field = focusedField();
      const fieldKey = vi.fn((event: KeyboardEvent) => event.stopPropagation());
      field.addEventListener('keydown', fieldKey);
      const chatEscape = vi.fn();
      document.addEventListener('keydown', chatEscape);

      const event = pressOn(field, { key: 'Escape', ctrlKey: true });
      document.removeEventListener('keydown', chatEscape);

      expect(tabSwitcher.cancel).toHaveBeenCalledTimes(1);
      expect(tabSwitcher.commit).not.toHaveBeenCalled();
      expect(event.defaultPrevented).toBe(true);
      expect(fieldKey).not.toHaveBeenCalled();
      expect(chatEscape).not.toHaveBeenCalled();
    });

    it('starts a switch before the focused field handles Ctrl+Tab itself', async () => {
      await onChat();
      const field = focusedField();
      const fieldKey = vi.fn();
      field.addEventListener('keydown', fieldKey);

      const event = pressOn(field, { key: 'Tab', ctrlKey: true });

      expect(tabSwitcher.step).toHaveBeenCalledWith(1);
      expect(event.defaultPrevented).toBe(true);
      expect(fieldKey).not.toHaveBeenCalled();
    });

    it('switches when a key arrives without Ctrl, and keeps that key from the composer', async () => {
      await onChat();
      press({ key: 'Tab', ctrlKey: true });

      const event = press({ key: 'a' });

      expect(tabSwitcher.commit).toHaveBeenCalledTimes(1);
      expect(event.defaultPrevented).toBe(true);
    });

    it('ignores a Ctrl release while no switch runs', () => {
      press({ key: 'Control' }, 'keyup');

      expect(tabSwitcher.commit).not.toHaveBeenCalled();
    });

    it('stops routing Ctrl+Tab once destroyed', async () => {
      await onChat();
      fixture.destroy();

      const event = press({ key: 'Tab', ctrlKey: true });

      expect(tabSwitcher.step).not.toHaveBeenCalled();
      expect(event.defaultPrevented).toBe(false);
    });

    it('leaves the key to the webview when there is nothing to switch to', async () => {
      await onChat();
      tabSwitcher.step.mockReturnValueOnce(false);

      const event = press({ key: 'Tab', ctrlKey: true });

      expect(event.defaultPrevented).toBe(false);
    });

    it.each([
      ['a dialog is open', () => document.body.appendChild(modalDialog())],
      [
        'a modal overlay is open',
        () => TestBed.createComponent(OpenModalOverlayStubComponent).detectChanges(),
      ],
      ['an overlay backdrop shows', () => document.body.appendChild(overlayBackdrop())],
      ['the command palette is open', () => TestBed.inject(UiStateService).togglePalette()],
      [
        'the project switcher is open',
        () => TestBed.inject(UiStateService).toggleProjectSwitcher(),
      ],
      ['the project is not ready', () => projectState.status.set('auth_required')],
    ])('is inert while %s', async (_case, arrange) => {
      await onChat();
      arrange();
      fixture.detectChanges();

      const event = press({ key: 'Tab', ctrlKey: true });

      expect(tabSwitcher.step).not.toHaveBeenCalled();
      expect(event.defaultPrevented).toBe(false);
    });

    it('is inert off the chat view', async () => {
      await TestBed.inject(Router).navigate(['/settings']);
      projectState.status.set('ready');
      fixture.detectChanges();

      press({ key: 'Tab', ctrlKey: true });

      expect(tabSwitcher.step).not.toHaveBeenCalled();
    });

    it('takes neither Cmd+Ctrl+Tab nor Ctrl+Alt+Tab', async () => {
      await onChat();

      press({ key: 'Tab', ctrlKey: true, metaKey: true });
      press({ key: 'Tab', ctrlKey: true, altKey: true });

      expect(tabSwitcher.step).not.toHaveBeenCalled();
    });

    function modalDialog(): HTMLElement {
      const dialog = document.createElement('div');
      dialog.setAttribute('aria-modal', 'true');
      dialog.setAttribute('data-testid', 'spec-modal');
      return dialog;
    }

    function overlayBackdrop(): HTMLElement {
      const backdrop = document.createElement('div');
      backdrop.className = 'cdk-overlay-backdrop cdk-overlay-backdrop-showing';
      backdrop.setAttribute('data-testid', 'spec-modal');
      return backdrop;
    }

    function focusedField(): HTMLInputElement {
      const field = document.createElement('input');
      field.setAttribute('data-testid', 'spec-modal');
      document.body.appendChild(field);
      field.focus();
      return field;
    }
  });
});

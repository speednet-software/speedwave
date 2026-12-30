import { describe, it, expect, vi, beforeEach } from 'vitest';
import { ComponentFixture, TestBed } from '@angular/core/testing';
import { UpdateNotificationComponent } from './update-notification.component';
import { TauriService } from '../services/tauri.service';
import { MockTauriService } from '../testing/mock-tauri.service';
import { createDeferred, type Deferred } from '../testing/deferred';
import { UPDATE_DOWNLOAD_PROGRESS_EVENT, UpdateDownloadProgressEvent } from '../models/update';

describe('UpdateNotificationComponent', () => {
  let component: UpdateNotificationComponent;
  let fixture: ComponentFixture<UpdateNotificationComponent>;
  let mockTauri: MockTauriService;

  beforeEach(async () => {
    mockTauri = new MockTauriService();

    mockTauri.invokeHandler = async (cmd: string) => {
      switch (cmd) {
        case 'get_platform':
          return 'macos';
        case 'check_for_update':
          return { kind: 'up_to_date' };
        case 'list_projects':
          return { projects: [{ name: 'test', dir: '/tmp/test' }], default_project: 'test' };
        case 'check_containers_running':
          return false;
        default:
          return undefined;
      }
    };

    await TestBed.configureTestingModule({
      imports: [UpdateNotificationComponent],
      providers: [{ provide: TauriService, useValue: mockTauri }],
    }).compileComponents();

    fixture = TestBed.createComponent(UpdateNotificationComponent);
    component = fixture.componentInstance;
    await fixture.whenStable();
  });

  it('creates the component', () => {
    expect(component).toBeTruthy();
  });

  describe('dismiss()', () => {
    it('sets dismissed to true', () => {
      component.dismissed = false;
      component.dismiss();
      expect(component.dismissed).toBe(true);
    });
  });

  describe('installAndRestart()', () => {
    it('sets installing to true while invoking', async () => {
      component.updateInfo = { version: '1.0.0', body: null, date: null, is_critical: false };
      const invokeSpy = vi.spyOn(mockTauri, 'invoke');
      const pendingInstall = createDeferred();
      mockTauri.invokeHandler = (cmd: string) =>
        cmd === 'install_update_and_reconcile' ? pendingInstall.promise : Promise.resolve();

      const promise = component.installAndRestart();
      expect(component.installing).toBe(true);
      pendingInstall.resolve();
      await promise;
      expect(invokeSpy).toHaveBeenCalledWith('install_update_and_reconcile', {
        expectedVersion: '1.0.0',
      });
      expect(component.installing).toBe(false);
    });

    it('clears error before invoking the update flow', async () => {
      component.updateInfo = { version: '1.0.0', body: null, date: null, is_critical: false };
      component.error = 'previous error';
      mockTauri.invokeHandler = async () => undefined;

      await component.installAndRestart();

      expect(component.error).toBe('');
    });

    it('sets error on failure', async () => {
      component.updateInfo = { version: '1.0.0', body: null, date: null, is_critical: false };
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'install_update_and_reconcile') throw new Error('install failed');
        return null;
      };

      await component.installAndRestart();

      expect(component.installing).toBe(false);
      expect(component.error).toBe('install failed');
    });

    it('passes expectedVersion to install_update_and_reconcile', async () => {
      component.updateInfo = { version: '1.2.3', body: null, date: null, is_critical: false };
      const invokeSpy = vi.spyOn(mockTauri, 'invoke');
      mockTauri.invokeHandler = async () => undefined;
      await component.installAndRestart();
      expect(invokeSpy).toHaveBeenCalledWith('install_update_and_reconcile', {
        expectedVersion: '1.2.3',
      });
    });

    it('switches to the newer version when the server changed it mid-install', async () => {
      component.updateInfo = { version: '1.2.3', body: null, date: null, is_critical: false };
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'install_update_and_reconcile') {
          throw new Error('Version mismatch: expected 1.2.3 but server returned 1.2.4');
        }
        if (cmd === 'check_for_update') {
          return {
            kind: 'update_available',
            version: '1.2.4',
            body: null,
            date: null,
            is_critical: false,
          };
        }
        return undefined;
      };

      await component.installAndRestart();

      expect(component.updateInfo?.version).toBe('1.2.4');
      expect(component.error).toBe('');
      expect(component.newerVersionNotice).toBe('A newer version v1.2.4 is available');
    });

    it('passes the newer version to a subsequent Update now', async () => {
      component.updateInfo = { version: '1.2.3', body: null, date: null, is_critical: false };
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'install_update_and_reconcile') throw new Error('version mismatch');
        if (cmd === 'check_for_update') {
          return {
            kind: 'update_available',
            version: '1.2.4',
            body: null,
            date: null,
            is_critical: false,
          };
        }
        return undefined;
      };
      await component.installAndRestart();

      const invokeSpy = vi.spyOn(mockTauri, 'invoke');
      mockTauri.invokeHandler = async () => undefined;
      await component.installAndRestart();

      expect(invokeSpy).toHaveBeenCalledWith('install_update_and_reconcile', {
        expectedVersion: '1.2.4',
      });
    });

    it('keeps the original error when the re-check reports the same version', async () => {
      component.updateInfo = { version: '1.2.3', body: null, date: null, is_critical: false };
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'install_update_and_reconcile') throw new Error('install failed');
        if (cmd === 'check_for_update') {
          return {
            kind: 'update_available',
            version: '1.2.3',
            body: null,
            date: null,
            is_critical: false,
          };
        }
        return undefined;
      };

      await component.installAndRestart();

      expect(component.updateInfo?.version).toBe('1.2.3');
      expect(component.error).toBe('install failed');
      expect(component.newerVersionNotice).toBe('');
    });

    it('keeps the original error when the re-check reports up to date', async () => {
      component.updateInfo = { version: '1.2.3', body: null, date: null, is_critical: false };
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'install_update_and_reconcile') throw new Error('install failed');
        if (cmd === 'check_for_update') return { kind: 'up_to_date' };
        return undefined;
      };

      await component.installAndRestart();

      expect(component.error).toBe('install failed');
      expect(component.newerVersionNotice).toBe('');
    });

    it('keeps the original error when the re-check itself fails', async () => {
      component.updateInfo = { version: '1.2.3', body: null, date: null, is_critical: false };
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'install_update_and_reconcile') throw new Error('install failed');
        if (cmd === 'check_for_update') throw new Error('network failed');
        return undefined;
      };

      await component.installAndRestart();

      expect(component.error).toBe('install failed');
      expect(component.newerVersionNotice).toBe('');
    });
  });

  describe('setupListeners() via the update_available event', () => {
    it('keeps the failing install error when the listener repeats the same version mid-install', async () => {
      component.updateInfo = { version: '1.2.3', body: null, date: null, is_critical: false };
      const pendingInstall = createDeferred();
      mockTauri.invokeHandler = (cmd: string) => {
        if (cmd === 'install_update_and_reconcile') return pendingInstall.promise;
        if (cmd === 'check_for_update') return Promise.resolve({ kind: 'up_to_date' });
        return Promise.resolve(undefined);
      };

      const installPromise = component.installAndRestart();

      mockTauri.dispatchEvent('update_available', {
        version: '1.2.3',
        body: null,
        date: null,
        is_critical: false,
      });

      expect(component.dismissed).toBe(false);

      pendingInstall.reject(new Error('install failed'));
      await installPromise;

      expect(component.error).toBe('install failed');
    });

    it('clears the notice and un-dismisses when the listener reports a different version while idle', () => {
      component.updateInfo = { version: '1.2.3', body: null, date: null, is_critical: false };
      component.installing = false;
      component.dismissed = true;
      component.newerVersionNotice = 'A newer version v1.2.4 is available';
      component.error = 'stale error';

      mockTauri.dispatchEvent('update_available', {
        version: '1.3.0',
        body: null,
        date: null,
        is_critical: false,
      });

      expect(component.updateInfo?.version).toBe('1.3.0');
      expect(component.dismissed).toBe(false);
      expect(component.error).toBe('');
      expect(component.newerVersionNotice).toBe('');
    });

    it('stays dismissed when the listener repeats the same version after Later', () => {
      component.updateInfo = { version: '1.2.3', body: null, date: null, is_critical: false };
      component.dismiss();

      mockTauri.dispatchEvent('update_available', {
        version: '1.2.3',
        body: null,
        date: null,
        is_critical: false,
      });

      expect(component.dismissed).toBe(true);
    });
  });

  describe('banner buttons', () => {
    function showBanner(isCritical = false): HTMLElement {
      mockTauri.dispatchEvent('update_available', {
        version: '1.2.3',
        body: null,
        date: null,
        is_critical: isCritical,
      });
      fixture.detectChanges();
      return fixture.nativeElement as HTMLElement;
    }

    function buttonLabels(root: HTMLElement): string[] {
      return [...root.querySelectorAll('button')].map((b) => b.textContent?.trim() ?? '');
    }

    it('starts the install on the first Update now click, with no confirm step', async () => {
      const root = showBanner();
      const invokeSpy = vi.spyOn(mockTauri, 'invoke');
      mockTauri.invokeHandler = async () => undefined;

      [...root.querySelectorAll('button')]
        .find((b) => b.textContent?.trim() === 'Update now')!
        .click();
      await fixture.whenStable();

      expect(invokeSpy).toHaveBeenCalledWith('install_update_and_reconcile', {
        expectedVersion: '1.2.3',
      });
    });

    it('never renders Confirm Update or Cancel, before or after the click', async () => {
      const root = showBanner();
      mockTauri.invokeHandler = () => createDeferred().promise;
      expect(buttonLabels(root)).toEqual(['Update now', 'Later']);

      root.querySelector('button')!.click();
      await fixture.whenStable();
      fixture.detectChanges();

      expect(buttonLabels(root)).toEqual(['Updating...', 'Later']);
      expect(root.textContent).not.toContain('Confirm Update');
      expect(root.textContent).not.toContain('Cancel');
    });

    it('disables the button and shows Updating... while the install runs', () => {
      const root = showBanner();
      mockTauri.invokeHandler = () => createDeferred().promise;

      void component.installAndRestart();
      fixture.detectChanges();

      const [install] = [...root.querySelectorAll('button')];
      expect(install.textContent?.trim()).toBe('Updating...');
      expect(install.disabled).toBe(true);
    });

    it('hides Later for a critical update', () => {
      expect(buttonLabels(showBanner(true))).toEqual(['Update now']);
    });

    it('warns about running containers next to Update now', async () => {
      mockTauri.invokeHandler = async (cmd: string) =>
        cmd === 'list_projects'
          ? { projects: [{ name: 'test', dir: '/tmp/test' }], default_project: 'test' }
          : cmd === 'check_containers_running'
            ? true
            : undefined;
      mockTauri.dispatchEvent('update_available', {
        version: '1.2.3',
        body: null,
        date: null,
        is_critical: false,
      });
      await fixture.whenStable();
      fixture.detectChanges();

      expect((fixture.nativeElement as HTMLElement).textContent).toContain(
        'Running containers will be interrupted'
      );
    });
  });

  describe('download progress', () => {
    const MB = 1024 * 1024;

    function banner(): HTMLElement | null {
      fixture.detectChanges();
      return (fixture.nativeElement as HTMLElement).querySelector('[data-testid="update-banner"]');
    }

    function progressBar(): HTMLElement | null {
      return (
        banner()?.querySelector<HTMLElement>(
          '[data-testid="update-progress"] [role="progressbar"]'
        ) ?? null
      );
    }

    function startInstall(): { pendingInstall: Deferred<void>; done: Promise<void> } {
      const pendingInstall = createDeferred();
      mockTauri.invokeHandler = (cmd: string) =>
        cmd === 'install_update_and_reconcile' ? pendingInstall.promise : Promise.resolve();
      component.updateInfo = { version: '1.2.3', body: null, date: null, is_critical: false };
      const done = component.installAndRestart();
      return { pendingInstall, done };
    }

    function report(progress: UpdateDownloadProgressEvent): void {
      mockTauri.dispatchEvent(UPDATE_DOWNLOAD_PROGRESS_EVENT, progress);
    }

    function buttons(): HTMLButtonElement[] {
      return [...(banner()?.querySelectorAll<HTMLButtonElement>('button') ?? [])];
    }

    it('says updating until the backend reports a chunk', () => {
      startInstall();

      expect(banner()?.textContent).toContain('updating...');
      expect(progressBar()).toBeNull();
    });

    it('replaces the updating label with percent and sizes while downloading', () => {
      startInstall();
      report({ downloaded: 12 * MB, total: 48 * MB, phase: 'downloading' });

      expect(banner()?.textContent).toContain('downloading 25% (12.0 MB / 48.0 MB)');
      expect(banner()?.textContent).not.toContain('updating...');
      expect(progressBar()?.getAttribute('aria-valuenow')).toBe('25');
      expect(progressBar()?.firstElementChild?.getAttribute('style')).toContain('width: 25%');
    });

    it('shows the downloaded size alone when the total is unknown', () => {
      startInstall();
      report({ downloaded: 12 * MB, total: null, phase: 'downloading' });

      expect(banner()?.textContent).toContain('downloading 12.0 MB');
      expect(progressBar()?.hasAttribute('aria-valuenow')).toBe(false);
      expect(progressBar()?.firstElementChild?.classList).toContain('animate-pulse');
    });

    it('announces the restart once the installer runs', () => {
      startInstall();
      report({ downloaded: 48 * MB, total: 48 * MB, phase: 'installing' });

      expect(banner()?.textContent).toContain('installing, the app will restart...');
      expect(progressBar()?.getAttribute('aria-valuenow')).toBe('100');
    });

    it('a failed install clears the bar and shows the error', async () => {
      const { pendingInstall, done } = startInstall();
      report({ downloaded: 12 * MB, total: 48 * MB, phase: 'downloading' });
      expect(progressBar()).not.toBeNull();

      report(null);
      pendingInstall.reject(new Error('install failed'));
      await done;

      expect(progressBar()).toBeNull();
      expect(banner()?.textContent).toContain('install failed');
      expect(buttons().every((b) => !b.disabled)).toBe(true);
    });

    it('shows the progress of an install started elsewhere and blocks a second one', async () => {
      mockTauri.dispatchEvent('update_available', {
        version: '1.2.3',
        body: null,
        date: null,
        is_critical: false,
      });
      const invokeSpy = vi.spyOn(mockTauri, 'invoke');

      report({ downloaded: 12 * MB, total: 48 * MB, phase: 'downloading' });

      expect(progressBar()).not.toBeNull();
      expect(banner()?.textContent).toContain('downloading 25% (12.0 MB / 48.0 MB)');
      expect(banner()?.textContent).not.toContain('update and restart now');
      expect(buttons().length).toBeGreaterThan(0);
      expect(buttons().every((b) => b.disabled)).toBe(true);
      await component.installAndRestart();
      expect(invokeSpy).not.toHaveBeenCalledWith('install_update_and_reconcile', expect.anything());
    });

    it('a null event, sent when an install started elsewhere fails, hides the bar again', () => {
      mockTauri.dispatchEvent('update_available', {
        version: '1.2.3',
        body: null,
        date: null,
        is_critical: false,
      });
      report({ downloaded: 48 * MB, total: 48 * MB, phase: 'installing' });
      expect(progressBar()).not.toBeNull();

      report(null);

      expect(progressBar()).toBeNull();
      expect(banner()?.textContent).toContain('update and restart now');
      expect(buttons().every((b) => !b.disabled)).toBe(true);
    });
  });
});

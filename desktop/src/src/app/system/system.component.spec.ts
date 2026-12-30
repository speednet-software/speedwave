import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import { ComponentFixture, TestBed } from '@angular/core/testing';
import { provideRouter } from '@angular/router';
import { SystemComponent } from './system.component';
import { TauriService } from '../services/tauri.service';
import { ProjectStateService } from '../services/project-state.service';
import { MockTauriService } from '../testing/mock-tauri.service';
import { createDeferred } from '../testing/deferred';
import { makeProject, makeService, makeSystemHealth } from '../testing/health-report';

describe('SystemComponent', () => {
  let component: SystemComponent;
  let fixture: ComponentFixture<SystemComponent>;
  let mockTauri: MockTauriService;

  beforeEach(async () => {
    mockTauri = new MockTauriService();
    mockTauri.invokeHandler = async (cmd: string) => {
      if (cmd === 'get_system_health') return makeSystemHealth();
      if (cmd === 'get_all_logs') return '';
      return undefined;
    };

    await TestBed.configureTestingModule({
      imports: [SystemComponent],
      providers: [{ provide: TauriService, useValue: mockTauri }, provideRouter([])],
    }).compileComponents();

    TestBed.inject(ProjectStateService).projects.set([
      { name: 'demo', dir: '/tmp/demo' },
      { name: 'other', dir: '/tmp/other' },
    ]);
    fixture = TestBed.createComponent(SystemComponent);
    component = fixture.componentInstance;
  });

  afterEach(() => {
    fixture.destroy();
  });

  const chooseProject = (name: string): void => {
    const select = fixture.nativeElement.querySelector(
      '[data-testid="project-filter"]'
    ) as HTMLSelectElement;
    select.value = name;
    select.dispatchEvent(new Event('change'));
    fixture.detectChanges();
  };

  const exportButton = (): HTMLButtonElement =>
    fixture.nativeElement.querySelector('[data-testid="logs-export"]') as HTMLButtonElement;

  const tab = (id: string): HTMLButtonElement =>
    fixture.nativeElement.querySelector(`[data-testid="system-tab-${id}"]`) as HTMLButtonElement;

  describe('tabs', () => {
    it('shows the Health tab first and the Logs tab on request', async () => {
      fixture.detectChanges();
      expect(fixture.nativeElement.querySelector('app-health-view')).not.toBeNull();
      expect(fixture.nativeElement.querySelector('app-logs-view')).toBeNull();
      expect(tab('health').getAttribute('aria-selected')).toBe('true');

      tab('logs').click();
      fixture.detectChanges();

      expect(fixture.nativeElement.querySelector('app-health-view')).toBeNull();
      expect(fixture.nativeElement.querySelector('app-logs-view')).not.toBeNull();
      expect(tab('logs').getAttribute('aria-selected')).toBe('true');
      expect(tab('health').getAttribute('aria-selected')).toBe('false');
    });

    it('marks the tabs and the panel with the tab roles and links them', () => {
      fixture.detectChanges();

      const list = fixture.nativeElement.querySelector('[role="tablist"]');
      const panel = fixture.nativeElement.querySelector('[role="tabpanel"]') as HTMLElement;
      expect(list).not.toBeNull();
      expect(tab('health').getAttribute('role')).toBe('tab');
      expect(tab('health').getAttribute('tabindex')).toBe('0');
      expect(tab('logs').getAttribute('tabindex')).toBe('-1');
      expect(panel.getAttribute('aria-labelledby')).toBe('system-tab-health');
    });

    it.each([
      ['ArrowRight', 'logs'],
      ['End', 'logs'],
    ])('%s moves from Health to %s and focuses it', (key, expected) => {
      fixture.detectChanges();
      document.body.appendChild(fixture.nativeElement);

      tab('health').dispatchEvent(new KeyboardEvent('keydown', { key, bubbles: true }));
      fixture.detectChanges();

      expect(component.tab()).toBe(expected);
      expect(document.activeElement).toBe(tab(expected));
      fixture.nativeElement.remove();
    });

    it.each(['ArrowLeft', 'Home'])('%s wraps back to Health', (key) => {
      fixture.detectChanges();
      tab('logs').click();
      fixture.detectChanges();

      tab('logs').dispatchEvent(new KeyboardEvent('keydown', { key, bubbles: true }));
      fixture.detectChanges();

      expect(component.tab()).toBe('health');
    });

    it('ignores other keys', () => {
      fixture.detectChanges();

      tab('health').dispatchEvent(new KeyboardEvent('keydown', { key: 'a', bubbles: true }));

      expect(component.tab()).toBe('health');
    });
  });

  describe('attention counter', () => {
    const count = (): HTMLElement | null =>
      fixture.nativeElement.querySelector('[data-testid="system-tab-count"]');

    it('shows nothing while every service runs', async () => {
      fixture.detectChanges();
      await fixture.whenStable();
      fixture.detectChanges();

      expect(count()).toBeNull();
    });

    it('counts services that exited or wait for a restart', async () => {
      mockTauri.invokeHandler = async (cmd: string) =>
        cmd === 'get_system_health'
          ? makeSystemHealth({
              projects: [
                makeProject('demo', {
                  services: [
                    makeService('claude', { state: 'exited', exit_code: 1 }),
                    makeService('mcp-hub', { restart_needed: { reason: 'settings changed' } }),
                    makeService('proxy'),
                  ],
                }),
              ],
            })
          : undefined;
      fixture.detectChanges();
      await vi.waitFor(() => {
        fixture.detectChanges();
        expect(count()?.textContent?.trim()).toBe('2');
      });
    });

    it('counts services near their memory limit and a VM near its allocation', async () => {
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd !== 'get_system_health') return undefined;
        const report = makeSystemHealth({
          projects: [
            makeProject('demo', {
              services: [makeService('claude', { memory: { used: 90, limit: 100 } })],
            }),
          ],
        });
        return { ...report, memory: { ...report.memory, vm_used: 90, vm_allocated: 100 } };
      };
      fixture.detectChanges();
      await vi.waitFor(() => {
        fixture.detectChanges();
        expect(count()?.textContent?.trim()).toBe('2');
      });
    });

    it('does not count a VM near its allocation when the memory read failed', async () => {
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd !== 'get_system_health') return undefined;
        const report = makeSystemHealth();
        return {
          ...report,
          memory: { ...report.memory, read_error: 'stats failed', vm_used: 90, vm_allocated: 100 },
        };
      };
      fixture.detectChanges();
      await fixture.whenStable();
      fixture.detectChanges();

      expect(count()).toBeNull();
    });

    it('is also shown while the Logs tab is open', async () => {
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'get_all_logs') return '';
        return cmd === 'get_system_health'
          ? makeSystemHealth({
              projects: [
                makeProject('demo', { services: [makeService('claude', { state: 'exited' })] }),
              ],
            })
          : undefined;
      };
      fixture.detectChanges();
      tab('logs').click();
      await vi.waitFor(() => {
        fixture.detectChanges();
        expect(count()?.textContent?.trim()).toBe('1');
      });
    });
  });

  describe('project filter', () => {
    it('opens on All projects with the export disabled and a hint', () => {
      fixture.detectChanges();

      const select = fixture.nativeElement.querySelector(
        '[data-testid="project-filter"]'
      ) as HTMLSelectElement;
      expect(select.selectedOptions[0].textContent?.trim()).toBe('All projects');
      expect(exportButton().disabled).toBe(true);
      expect(
        fixture.nativeElement.querySelector('[data-testid="logs-export-hint"]')?.textContent
      ).toContain('Choose a project to export diagnostics');
    });

    it('lists the registered projects in settings order after All projects', () => {
      fixture.detectChanges();

      const options = Array.from(
        fixture.nativeElement.querySelectorAll('[data-testid="project-filter"] option')
      ).map((o) => (o as HTMLOptionElement).textContent?.trim());
      expect(options).toEqual(['All projects', 'demo', 'other']);
    });

    it('enables the export for a chosen project and hides the hint', () => {
      fixture.detectChanges();

      chooseProject('other');

      expect(exportButton().disabled).toBe(false);
      expect(fixture.nativeElement.querySelector('[data-testid="logs-export-hint"]')).toBeNull();
    });

    it('asks the logs of every project for All projects and of the chosen one otherwise', async () => {
      const invokeSpy = vi.spyOn(mockTauri, 'invoke');
      fixture.detectChanges();
      tab('logs').click();
      fixture.detectChanges();
      await vi.waitFor(() =>
        expect(invokeSpy).toHaveBeenCalledWith('get_all_logs', { project: null, tail: 500 })
      );

      chooseProject('other');

      await vi.waitFor(() =>
        expect(invokeSpy).toHaveBeenCalledWith('get_all_logs', { project: 'other', tail: 500 })
      );
    });
  });

  describe('export diagnostics', () => {
    beforeEach(() => {
      fixture.detectChanges();
      chooseProject('demo');
    });

    it('export-diagnostics invokes the matching tauri command and opens the confirmation dialog with the resulting path', async () => {
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'get_system_health') return makeSystemHealth();
        if (cmd === 'export_diagnostics') return '/tmp/speedwave-diag.zip';
        return undefined;
      };
      fixture.detectChanges();
      const invokeSpy = vi.spyOn(mockTauri, 'invoke');

      expect(
        fixture.nativeElement.querySelector('[data-testid="export-diagnostics-overlay"]')
      ).toBeNull();

      const btn = fixture.nativeElement.querySelector(
        '[data-testid="logs-export"]'
      ) as HTMLButtonElement;
      btn.click();
      await fixture.whenStable();
      fixture.detectChanges();

      expect(invokeSpy).toHaveBeenCalledWith(
        'export_diagnostics',
        expect.objectContaining({ project: 'demo' })
      );
      expect(component.diagnosticsExporting()).toBe(false);
      expect(component.diagnosticsPath()).toBe('/tmp/speedwave-diag.zip');
      expect(component.exportDialogOpen()).toBe(true);

      expect(document.querySelector('[data-testid="export-diagnostics-overlay"]')).not.toBeNull();
      const note = document.querySelector('[data-testid="modal-note"]');
      expect(note?.textContent).toContain('/tmp/speedwave-diag.zip');
    });

    describe('export window selector', () => {
      const mockExport = (): void => {
        mockTauri.invokeHandler = async (cmd: string) => {
          if (cmd === 'get_system_health') return makeSystemHealth();
          if (cmd === 'export_diagnostics') return '/tmp/speedwave-diag.zip';
          return undefined;
        };
      };

      const selector = (): HTMLSelectElement =>
        fixture.nativeElement.querySelector(
          '[data-testid="logs-export-window"]'
        ) as HTMLSelectElement;

      const choose = (value: string): void => {
        const el = selector();
        el.value = value;
        el.dispatchEvent(new Event('change'));
        fixture.detectChanges();
      };

      const clickExport = async (): Promise<void> => {
        (
          fixture.nativeElement.querySelector('[data-testid="logs-export"]') as HTMLButtonElement
        ).click();
        await fixture.whenStable();
        fixture.detectChanges();
      };

      it('offers 2 h, 24 h, 7 days and 30 days with 7 days selected', async () => {
        mockExport();
        fixture.detectChanges();

        const options = Array.from(selector().options).map((o) => [o.value, o.textContent?.trim()]);
        expect(options).toEqual([
          ['2h', '2 h'],
          ['24h', '24 h'],
          ['7d', '7 days'],
          ['30d', '30 days'],
        ]);
        expect(selector().value).toBe('7d');
        expect(component.exportWindow()).toBe('7d');
      });

      it('passes the default window to export_diagnostics', async () => {
        mockExport();
        fixture.detectChanges();
        const invokeSpy = vi.spyOn(mockTauri, 'invoke');

        await clickExport();

        expect(invokeSpy).toHaveBeenCalledWith('export_diagnostics', {
          project: 'demo',
          window: '7d',
        });
      });

      it.each(['2h', '24h', '30d'])(
        'passes the chosen window %s to export_diagnostics',
        async (value) => {
          mockExport();
          fixture.detectChanges();
          const invokeSpy = vi.spyOn(mockTauri, 'invoke');

          choose(value);
          await clickExport();

          expect(invokeSpy).toHaveBeenCalledWith('export_diagnostics', {
            project: 'demo',
            window: value,
          });
        }
      );

      it('ignores a value outside the four windows', async () => {
        mockExport();
        fixture.detectChanges();

        choose('24h');
        component['onExportWindowChange']({ target: { value: '1y' } } as unknown as Event);

        expect(component.exportWindow()).toBe('24h');
      });

      it('does not remember the choice: a new visit starts on 7 days', async () => {
        mockExport();
        fixture.detectChanges();
        choose('30d');
        await clickExport();
        expect(component.exportWindow()).toBe('30d');

        const revisit = TestBed.createComponent(SystemComponent);
        expect(revisit.componentInstance.exportWindow()).toBe('7d');
        revisit.destroy();
      });

      it('is disabled while an export is in flight', async () => {
        const gate = createDeferred<string>();
        mockTauri.invokeHandler = async (cmd: string) => {
          if (cmd === 'get_system_health') return makeSystemHealth();
          if (cmd === 'export_diagnostics') return gate.promise;
          return undefined;
        };
        fixture.detectChanges();

        (
          fixture.nativeElement.querySelector('[data-testid="logs-export"]') as HTMLButtonElement
        ).click();
        fixture.detectChanges();
        expect(selector().disabled).toBe(true);

        gate.resolve('/tmp/speedwave-diag.zip');
        await vi.waitFor(() => expect(component.diagnosticsExporting()).toBe(false));
        fixture.detectChanges();
        expect(selector().disabled).toBe(false);
      });
    });

    it('does not open the export dialog when the backend returns an empty path', async () => {
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'get_system_health') return makeSystemHealth();
        if (cmd === 'export_diagnostics') return '   ';
        return undefined;
      };
      fixture.detectChanges();

      (
        fixture.nativeElement.querySelector('[data-testid="logs-export"]') as HTMLButtonElement
      ).click();
      await fixture.whenStable();
      fixture.detectChanges();

      expect(component.exportDialogOpen()).toBe(false);
      expect(document.querySelector('[data-testid="export-diagnostics-overlay"]')).toBeNull();
    });

    it('copy button writes the path to the clipboard and flips its label to copied', async () => {
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'get_system_health') return makeSystemHealth();
        if (cmd === 'export_diagnostics') return '/tmp/speedwave-diag.zip';
        return undefined;
      };
      const writeText = vi.fn().mockResolvedValue(undefined);
      Object.defineProperty(navigator, 'clipboard', {
        value: { writeText },
        configurable: true,
      });
      fixture.detectChanges();

      (
        fixture.nativeElement.querySelector('[data-testid="logs-export"]') as HTMLButtonElement
      ).click();
      await fixture.whenStable();
      fixture.detectChanges();

      const copyBtn = document.querySelector(
        '[data-testid="export-diagnostics-copy"]'
      ) as HTMLButtonElement;
      expect(copyBtn.textContent?.trim()).toBe('copy path');
      copyBtn.click();
      await fixture.whenStable();
      fixture.detectChanges();

      expect(writeText).toHaveBeenCalledWith('/tmp/speedwave-diag.zip');
      expect(component.diagnosticsCopied()).toBe(true);
      const updated = document.querySelector(
        '[data-testid="export-diagnostics-copy"]'
      ) as HTMLButtonElement;
      expect(updated.textContent?.trim()).toBe('copied ✓');
    });

    it('close button dismisses the dialog and clears the transient copy state', async () => {
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'get_system_health') return makeSystemHealth();
        if (cmd === 'export_diagnostics') return '/tmp/speedwave-diag.zip';
        return undefined;
      };
      fixture.detectChanges();

      (
        fixture.nativeElement.querySelector('[data-testid="logs-export"]') as HTMLButtonElement
      ).click();
      await fixture.whenStable();
      fixture.detectChanges();
      component.diagnosticsCopied.set(true);

      (
        document.querySelector('[data-testid="export-diagnostics-close"]') as HTMLButtonElement
      ).click();
      fixture.detectChanges();

      expect(component.exportDialogOpen()).toBe(false);
      expect(component.diagnosticsCopied()).toBe(false);
      expect(document.querySelector('[data-testid="export-diagnostics-overlay"]')).toBeNull();
    });

    it('clipboard rejection shows the failure in the error bar and closes the dialog', async () => {
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'get_system_health') return makeSystemHealth();
        if (cmd === 'export_diagnostics') return '/tmp/speedwave-diag.zip';
        return undefined;
      };
      Object.defineProperty(navigator, 'clipboard', {
        value: { writeText: vi.fn().mockRejectedValue(new Error('clipboard denied')) },
        configurable: true,
      });
      fixture.detectChanges();

      (
        fixture.nativeElement.querySelector('[data-testid="logs-export"]') as HTMLButtonElement
      ).click();
      await fixture.whenStable();
      fixture.detectChanges();
      (
        document.querySelector('[data-testid="export-diagnostics-copy"]') as HTMLButtonElement
      ).click();
      await fixture.whenStable();
      fixture.detectChanges();

      expect(component.exportDialogOpen()).toBe(false);
      expect(component.error()).toContain('clipboard denied');
    });

    it('export-diagnostics surfaces backend errors in the error bar', async () => {
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'get_system_health') return makeSystemHealth();
        if (cmd === 'export_diagnostics') throw new Error('zip failed');
        return undefined;
      };
      fixture.detectChanges();

      const btn = fixture.nativeElement.querySelector(
        '[data-testid="logs-export"]'
      ) as HTMLButtonElement;
      btn.click();
      await fixture.whenStable();
      fixture.detectChanges();

      expect(component.diagnosticsExporting()).toBe(false);
      const banner = fixture.nativeElement.querySelector('[data-testid="export-error"]');
      expect(banner?.textContent).toContain('zip failed');
    });
  });
});

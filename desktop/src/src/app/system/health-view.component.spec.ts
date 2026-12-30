import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import { ComponentFixture, TestBed } from '@angular/core/testing';
import { provideRouter } from '@angular/router';
import { HealthViewComponent } from './health-view.component';
import { TauriService } from '../services/tauri.service';
import { MockTauriService } from '../testing/mock-tauri.service';
import {
  makeProject,
  makeService,
  makeServiceIn,
  makeSystemHealth,
} from '../testing/health-report';
import type { BridgeHealth, BridgeState, DetectedIde, SystemHealthReport } from '../models/health';

function ide(port: number): DetectedIde {
  return {
    ide_name: 'cursor',
    port,
    ws_url: null,
    workspace_folders: [],
    suggested: false,
    used_by: null,
  };
}

function bridge(project: string, port: number | null, state: BridgeState): BridgeHealth {
  return { project, bridge: 'ide', port, state, error: null };
}

describe('HealthViewComponent', () => {
  let fixture: ComponentFixture<HealthViewComponent>;
  let mockTauri: MockTauriService;
  let commands: { name: string; args: unknown }[];
  let report: SystemHealthReport;

  beforeEach(async () => {
    vi.useFakeTimers({ toFake: ['Date'] });
    vi.setSystemTime(new Date('2026-12-27T13:12:00Z'));
    commands = [];
    report = makeSystemHealth();
    mockTauri = new MockTauriService();
    mockTauri.invokeHandler = async (cmd: string, args?: unknown) => {
      if (cmd === 'get_system_health') return report;
      commands.push({ name: cmd, args });
      return undefined;
    };
    await TestBed.configureTestingModule({
      imports: [HealthViewComponent],
      providers: [
        { provide: TauriService, useValue: mockTauri },
        provideRouter([{ path: 'integrations', children: [] }]),
      ],
    }).compileComponents();
    fixture = TestBed.createComponent(HealthViewComponent);
  });

  afterEach(() => {
    fixture.destroy();
    vi.useRealTimers();
  });

  async function show(next: SystemHealthReport = report): Promise<void> {
    report = next;
    fixture.detectChanges();
    await vi.waitFor(() => {
      fixture.detectChanges();
      expect(fixture.nativeElement.querySelector('[data-testid="health-checking"]')).toBeNull();
    });
  }

  const el = (id: string): HTMLElement | null =>
    fixture.nativeElement.querySelector(`[data-testid="${id}"]`);
  const text = (id: string): string => el(id)?.textContent?.replace(/\s+/g, ' ').trim() ?? '';
  const click = async (id: string): Promise<void> => {
    (el(id) as HTMLButtonElement).click();
    await fixture.whenStable();
    fixture.detectChanges();
  };
  const overlay = (id: string): HTMLElement | null =>
    document.querySelector(`[data-testid="${id}"]`);

  function projectWith(
    name: string,
    overrides: Partial<ReturnType<typeof makeProject>> = {}
  ): ReturnType<typeof makeProject> {
    return makeProject(name, overrides);
  }

  describe('before the first report', () => {
    it('shows a neutral checking line', () => {
      fixture.detectChanges();

      expect(el('health-checking')).not.toBeNull();
      expect(el('health-summary')).toBeNull();
    });
  });

  describe('change from the organization', () => {
    it('shows the fields of an applied change until it is dismissed', async () => {
      await show(makeSystemHealth({ mdm_applied: ['access mode', 'telemetry policy'] }));

      expect(text('system-mdm-applied')).toContain(
        'Organization settings applied: access mode, telemetry policy'
      );

      expect(text('system-mdm-dismiss')).toBe('Dismiss');

      await click('system-mdm-dismiss');

      expect(el('system-mdm-applied')).toBeNull();
    });

    it('shows no notice when the report carries no applied change', async () => {
      await show();

      expect(el('system-mdm-applied')).toBeNull();
    });
  });

  describe('summary', () => {
    it('says everything runs and counts running projects and containers', async () => {
      await show(makeSystemHealth({ projects: [projectWith('a'), projectWith('b')] }));

      expect(text('health-summary-text')).toBe('All services running');
      expect(text('health-summary-meta')).toBe('2 projects running in the VM · 4 containers up');
    });

    it.each([
      [
        'an expected service without a container in a running project',
        [
          projectWith('a', {
            services: [makeService('claude'), makeServiceIn('mcp-hub', 'not_created')],
          }),
        ],
        '1 service not running',
      ],
      [
        'a stopped service in a running project',
        [
          projectWith('a', {
            services: [makeService('claude'), makeServiceIn('mcp-hub', 'stopped')],
          }),
        ],
        '1 service not running',
      ],
      [
        'a second project that was never started',
        [
          projectWith('a'),
          projectWith('b', {
            services: [
              makeServiceIn('claude', 'not_created'),
              makeServiceIn('mcp-hub', 'not_created'),
            ],
          }),
        ],
        '2 services not running',
      ],
    ])('is neutral, not "all running", with %s', async (_case, projects, expected) => {
      await show(makeSystemHealth({ projects }));

      expect(text('health-summary-text')).toBe(expected);
      expect(el('health-summary')?.querySelector('.dot')?.getAttribute('style')).toContain(
        'var(--ink-mute)'
      );
    });

    it('is neutral while the VM runs without containers', async () => {
      await show(makeSystemHealth({ projects: [] }));

      expect(text('health-summary-text')).toBe('No project has containers in the VM');
      expect(el('health-summary')?.querySelector('.dot')?.getAttribute('style')).toContain(
        'var(--ink-mute)'
      );
    });

    it('is neutral when every project is stopped or not created', async () => {
      await show(
        makeSystemHealth({
          projects: [
            projectWith('a', { services: [makeServiceIn('claude', 'stopped')] }),
            projectWith('b', { services: [makeServiceIn('claude', 'not_created')] }),
          ],
        })
      );

      expect(text('health-summary-text')).toBe('No service is running');
      expect(text('health-summary-text')).not.toContain('All services');
    });

    it('is not green when the read failed and the last read is empty', async () => {
      await show(makeSystemHealth({ read_error: 'timed out', projects: [] }));

      expect(text('health-summary-text')).toBe('The containers could not be read');
      expect(el('health-summary')?.querySelector('.dot')?.getAttribute('style')).toContain(
        'var(--amber)'
      );
    });

    it('names services that ended unexpectedly and services waiting for a restart', async () => {
      await show(
        makeSystemHealth({
          projects: [
            projectWith('a', {
              services: [
                makeServiceIn('claude', 'exited'),
                makeService('mcp-hub', { restart_needed: { reason: 'settings changed' } }),
              ],
            }),
          ],
        })
      );

      expect(text('health-summary-text')).toBe(
        '1 service ended unexpectedly, 1 waiting for restart'
      );
      expect(el('health-summary')?.querySelector('.dot')?.getAttribute('style')).toContain(
        'var(--red)'
      );
    });
  });

  describe('service states', () => {
    beforeEach(async () => {
      await show(
        makeSystemHealth({
          projects: [
            projectWith('a', {
              services: [
                makeService('claude', { started_at: '2026-12-27T09:59:00Z' }),
                makeService('proxy', {
                  state: 'exited',
                  exit_code: 137,
                  started_at: '2026-12-27T09:00:00Z',
                  finished_at: '2026-12-27T13:08:00Z',
                }),
                makeService('mcp-hub', { state: 'stopped', finished_at: '2026-12-27T13:00:00Z' }),
                makeService('mcp-slack', { state: 'not_created', started_at: null }),
              ],
            }),
          ],
        })
      );
    });

    const row = (service: string): string => text(`health-service-a-${service}`);

    it('shows a running service with its uptime', () => {
      expect(row('claude')).toContain('running · up 3h 13m');
    });

    it('shows an exited service with its exit code and the time since it ended', () => {
      expect(row('proxy')).toContain('exited (code 137) · 4m ago');
    });

    it('never describes an exit code as running out of memory', () => {
      expect(row('proxy').toLowerCase()).not.toContain('memory');
    });

    it('shows a stopped service with the time since it stopped', () => {
      expect(row('mcp-hub')).toContain('stopped · 12m ago');
    });

    it('shows a service without a container as not created', () => {
      expect(row('mcp-slack')).toContain('not created');
    });

    it('labels the main button Restart, Start or Create by state', () => {
      expect(text('health-restart-a-claude')).toBe('Restart');
      expect(text('health-restart-a-proxy')).toBe('Restart');
      expect(text('health-restart-a-mcp-hub')).toBe('Start');
      expect(text('health-restart-a-mcp-slack')).toBe('Create');
    });

    it('offers Stop for a running service only', () => {
      expect(el('health-stop-a-claude')).not.toBeNull();
      expect(el('health-stop-a-proxy')).toBeNull();
      expect(el('health-stop-a-mcp-hub')).toBeNull();
      expect(el('health-stop-a-mcp-slack')).toBeNull();
    });

    it('gives the buttons accessible names with the service and the project', () => {
      expect(el('health-restart-a-claude')?.getAttribute('aria-label')).toBe('Restart claude in a');
      expect(el('health-stop-a-claude')?.getAttribute('aria-label')).toBe('Stop claude in a');
    });

    it('shows nothing about restarts while restart_needed is null', () => {
      expect(el('health-restart-needed')).toBeNull();
    });
  });

  describe('restart needed', () => {
    it('shows the label and the reason when the report carries restart_needed', async () => {
      await show(
        makeSystemHealth({
          projects: [
            projectWith('a', {
              services: [
                makeService('mcp-hub', { restart_needed: { reason: 'policy changed at 14:02' } }),
              ],
            }),
          ],
        })
      );

      expect(text('health-restart-needed')).toBe('restart needed');
      expect(text('health-service-a-mcp-hub')).toContain('policy changed at 14:02');
      expect(el('health-restart-a-mcp-hub')).not.toBeNull();
    });
  });

  describe('operations without sessions', () => {
    beforeEach(async () => {
      await show(
        makeSystemHealth({
          projects: [
            projectWith('a', { sessions: { chat: 0, cli: 0 } }),
            projectWith('idle', {
              sessions: null,
              services: [makeServiceIn('claude', 'stopped'), makeService('mcp-hub')],
            }),
          ],
        })
      );
    });

    it('restarts a service at once', async () => {
      await click('health-restart-a-mcp-hub');

      expect(commands).toContainEqual({
        name: 'restart_service',
        args: { project: 'a', service: 'mcp-hub' },
      });
      expect(overlay('health-confirm')).toBeNull();
    });

    it('restarts and stops claude at once when no session runs', async () => {
      await click('health-restart-a-claude');
      await click('health-stop-a-claude');

      expect(commands.map((c) => c.name)).toEqual(['restart_service', 'stop_service']);
      expect(overlay('health-confirm')).toBeNull();
    });

    it('stops and restarts a project at once when no session runs', async () => {
      await click('health-stop-project-a');
      await click('health-restart-project-a');

      expect(commands.filter((c) => c.name.endsWith('_project'))).toEqual([
        { name: 'stop_project', args: { project: 'a' } },
        { name: 'restart_project', args: { project: 'a' } },
      ]);
      expect(overlay('health-confirm')).toBeNull();
    });

    it('restarts the claude service of a project whose claude container does not run at once', async () => {
      await click('health-restart-idle-claude');

      expect(commands).toEqual([
        { name: 'restart_service', args: { project: 'idle', service: 'claude' } },
      ]);
      expect(overlay('health-confirm')).toBeNull();
    });
  });

  describe('operations with sessions', () => {
    beforeEach(async () => {
      await show(
        makeSystemHealth({ projects: [projectWith('a', { sessions: { chat: 2, cli: 1 } })] })
      );
    });

    it('asks before stopping the project and lists the sessions that will end', async () => {
      await click('health-stop-project-a');

      expect(commands).toEqual([]);
      expect(overlay('health-confirm')).not.toBeNull();
      expect(overlay('modal-title')?.textContent).toContain('Stop project a?');
      const body = overlay('modal-body')?.textContent ?? '';
      expect(body).toContain('2 chat tabs in Desktop');
      expect(body).toContain('1 CLI session');
      expect(body).toContain('stay in history');
    });

    it('runs the operation after the confirmation', async () => {
      await click('health-restart-project-a');

      (overlay('health-confirm-ok') as HTMLButtonElement).click();
      await fixture.whenStable();

      expect(commands).toEqual([{ name: 'restart_project', args: { project: 'a' } }]);
    });

    it('drops the operation when the dialog is cancelled', async () => {
      await click('health-stop-project-a');

      (overlay('health-confirm-cancel') as HTMLButtonElement).click();
      fixture.detectChanges();

      expect(commands).toEqual([]);
      expect(overlay('health-confirm')).toBeNull();
    });

    it('asks before restarting or stopping the claude service', async () => {
      await click('health-restart-a-claude');
      expect(overlay('modal-title')?.textContent).toContain('Restart claude in a?');
      (overlay('health-confirm-cancel') as HTMLButtonElement).click();
      fixture.detectChanges();

      await click('health-stop-a-claude');
      expect(overlay('modal-title')?.textContent).toContain('Stop claude in a?');
      expect(commands).toEqual([]);
    });

    it('does not ask for another service', async () => {
      await click('health-restart-a-mcp-hub');
      await click('health-stop-a-mcp-hub');

      expect(commands.map((c) => c.name)).toEqual(['restart_service', 'stop_service']);
    });
  });

  describe('operations with an unknown session count', () => {
    beforeEach(async () => {
      await show(makeSystemHealth({ projects: [projectWith('a', { sessions: null })] }));
    });

    it.each(['health-stop-project-a', 'health-restart-project-a'])(
      '%s asks first and says the count is unknown',
      async (id) => {
        await click(id);

        expect(commands).toEqual([]);
        expect(overlay('modal-body')?.textContent).toContain('unknown');
      }
    );

    it.each(['health-restart-a-claude', 'health-stop-a-claude'])('%s asks first', async (id) => {
      await click(id);

      expect(commands).toEqual([]);
      expect(overlay('health-confirm')).not.toBeNull();
    });

    it('runs after the confirmation', async () => {
      await click('health-stop-project-a');

      (overlay('health-confirm-ok') as HTMLButtonElement).click();
      await fixture.whenStable();

      expect(commands).toEqual([{ name: 'stop_project', args: { project: 'a' } }]);
    });
  });

  describe('failed operation', () => {
    it('shows the error and lets it be dismissed', async () => {
      mockTauri.invokeHandler = async (cmd: string) => {
        if (cmd === 'get_system_health') return report;
        throw new Error('SecurityCheck failed');
      };
      await show();

      await click('health-restart-test-mcp-hub');

      expect(text('health-action-error')).toContain('SecurityCheck failed');
    });
  });

  describe('stopped project', () => {
    it('offers Start project and no Stop project', async () => {
      await show(
        makeSystemHealth({
          projects: [
            projectWith('a', {
              sessions: null,
              services: [makeServiceIn('claude', 'stopped'), makeServiceIn('mcp-hub', 'stopped')],
            }),
          ],
        })
      );

      expect(el('health-start-project-a')).not.toBeNull();
      expect(el('health-stop-project-a')).toBeNull();
      expect(el('health-restart-project-a')).toBeNull();

      await click('health-start-project-a');
      expect(commands).toEqual([{ name: 'start_project', args: { project: 'a' } }]);
    });
  });

  describe('running project', () => {
    it('offers Restart project and Stop project and no Start project', async () => {
      await show();

      expect(el('health-restart-project-test')).not.toBeNull();
      expect(el('health-stop-project-test')).not.toBeNull();
      expect(el('health-start-project-test')).toBeNull();
    });

    it('does not count a project as running when only another service runs', async () => {
      await show(
        makeSystemHealth({
          projects: [
            projectWith('a', {
              services: [makeServiceIn('claude', 'exited'), makeService('proxy')],
            }),
          ],
        })
      );

      expect(el('health-start-project-a')).not.toBeNull();
      expect(el('health-stop-project-a')).toBeNull();
      expect(text('health-summary-meta')).toContain('0 projects running');
    });
  });

  describe('project outside the config', () => {
    beforeEach(async () => {
      await show(
        makeSystemHealth({
          projects: [projectWith('gone', { in_config: false, sessions: { chat: 0, cli: 0 } })],
        })
      );
    });

    it('says so and offers only Stop project', () => {
      expect(text('health-project-who')).toBe('not in your projects');
      expect(el('health-stop-project-gone')).not.toBeNull();
      expect(el('health-restart-project-gone')).toBeNull();
      expect(el('health-start-project-gone')).toBeNull();
    });

    it('offers no button on its services', () => {
      expect(el('health-restart-gone-claude')).toBeNull();
      expect(el('health-stop-gone-claude')).toBeNull();
    });
  });

  describe('who uses a project', () => {
    it('names chat tabs and CLI sessions, or no sessions', async () => {
      await show(
        makeSystemHealth({
          projects: [
            projectWith('a', { sessions: { chat: 2, cli: 1 } }),
            projectWith('b', { sessions: { chat: 0, cli: 0 } }),
          ],
        })
      );

      const who = Array.from(
        fixture.nativeElement.querySelectorAll('[data-testid="health-project-who"]')
      ).map((n) => (n as HTMLElement).textContent?.trim());
      expect(who).toEqual(['2 Desktop chat tabs, 1 CLI session', 'no sessions']);
    });
  });

  describe('VM stopped', () => {
    it('shows the VM as stopped and a message in place of projects', async () => {
      await show(makeSystemHealth({ vm: { running: false, vm_type: 'Lima' }, projects: [] }));

      expect(text('health-summary-text')).toBe('The VM is stopped');
      expect(text('health-vm')).toContain('stopped');
      expect(text('health-vm-stopped')).toContain('The VM is not running');
      expect(el('health-read-error')).toBeNull();
    });
  });

  describe('read error', () => {
    it('shows the error above the last read and retries on request', async () => {
      await show(makeSystemHealth({ read_error: 'nerdctl ps timed out' }));

      expect(text('health-read-error')).toContain('nerdctl ps timed out');
      expect(el('health-project-test')).not.toBeNull();
      const fetches = vi.spyOn(mockTauri, 'invoke');

      await click('health-retry');

      expect(fetches).toHaveBeenCalledWith('get_system_health', {});
    });

    it('shows no error bar when the read worked', async () => {
      await show();

      expect(el('health-read-error')).toBeNull();
    });
  });

  describe('host section', () => {
    it('shows the PII NER detector state, port and a CLI holder with its PID', async () => {
      report = makeSystemHealth();
      report.host.pii_ner = { state: 'ready', port: 51734, holder: { kind: 'cli', pid: 4812 } };
      await show(report);

      expect(text('health-pii-ner')).toContain('ready');
      expect(text('health-pii-ner')).toContain('port 51734 · held by CLI session (PID 4812)');
    });

    it('names Desktop as the holder', async () => {
      report = makeSystemHealth();
      report.host.pii_ner = { state: 'loading', port: 51734, holder: { kind: 'desktop' } };
      await show(report);

      expect(text('health-pii-ner')).toContain('loading');
      expect(text('health-pii-ner')).toContain('held by Desktop');
    });

    it('shows mcp-os and that no IDE bridge runs', async () => {
      report = makeSystemHealth();
      report.host.mcp_os.running = false;
      report.host.detected_ides = [ide(49820)];
      await show();

      expect(text('health-mcpos')).toContain('stopped');
      expect(text('health-bridge-count')).toBe('0/0 connected');
      expect(text('health-bridge')).toContain('1 detected');
      expect(el('bridge-connect-link')).toBeNull();
    });

    it('counts connected bridges over running ide bridges', async () => {
      report = makeSystemHealth({
        bridges: [
          bridge('resql', 52811, 'connected'),
          bridge('beta', 52812, 'listening'),
          bridge('gamma', null, 'failed'),
        ],
      });
      await show();

      expect(text('health-bridge-count')).toBe('1/2 connected');
    });

    it('offers no connect link while no window is detected', async () => {
      report = makeSystemHealth({ bridges: [bridge('beta', 52812, 'listening')] });
      await show();

      expect(el('bridge-connect-link')).toBeNull();
    });

    it('offers the connect link of a listening bridge when a window is detected', async () => {
      report = makeSystemHealth({ bridges: [bridge('beta', 52812, 'listening')] });
      report.host.detected_ides = [ide(49820)];
      await show();

      expect(el('bridge-connect-link')).not.toBeNull();
    });

    it('links the connect hint of an ide row to the IDE subsection of its own project', async () => {
      report = makeSystemHealth({
        bridges: [bridge('beta', 52812, 'listening'), bridge('resql', 52811, 'listening')],
      });
      report.host.detected_ides = [ide(49820)];
      await show();

      const hrefs = Array.from(
        fixture.nativeElement.querySelectorAll('[data-testid="bridge-connect-link"]')
      ).map((link) => (link as HTMLElement).getAttribute('href'));
      expect(hrefs).toEqual(['/projects/beta/ide', '/projects/resql/ide']);
    });

    it('offers no connect link on a bridge that is not the IDE bridge', async () => {
      report = makeSystemHealth({
        bridges: [{ ...bridge('beta', 52812, 'listening'), bridge: 'figma' }],
      });
      report.host.detected_ides = [ide(49820)];
      await show();

      expect(el('bridge-connect-link')).toBeNull();
    });
  });

  describe('bridges table', () => {
    const cells = (id: string): string[] =>
      Array.from(el(id)?.querySelectorAll('td') ?? []).map((td) => td.textContent?.trim() ?? '');

    it('lists a row per project and bridge with port and state', async () => {
      await show(
        makeSystemHealth({
          bridges: [
            { project: 'resql', bridge: 'figma', port: 53107, state: 'connected', error: null },
            { project: 'speedwave', bridge: 'figma', port: 53111, state: 'listening', error: null },
          ],
        })
      );

      expect(cells('health-bridge-resql-figma')).toEqual(['resql', 'figma', '53107', 'connected']);
      expect(cells('health-bridge-speedwave-figma')).toEqual([
        'speedwave',
        'figma',
        '53111',
        'listening',
      ]);
    });

    it('lists the ide rows with the other bridges in the one table', async () => {
      report = makeSystemHealth({
        bridges: [
          bridge('resql', 52811, 'connected'),
          bridge('beta', 52812, 'listening'),
          { ...bridge('resql', 52900, 'connected'), bridge: 'figma-export' },
        ],
      });
      await show();

      expect(cells('health-bridge-resql-ide')).toEqual(['resql', 'ide', '52811', 'connected']);
      expect(cells('health-bridge-beta-ide')).toEqual(['beta', 'ide', '52812', 'listening']);
      expect(cells('health-bridge-resql-figma-export')).toEqual([
        'resql',
        'figma-export',
        '52900',
        'connected',
      ]);
    });

    it('shows a failed bridge without a port and with its error', async () => {
      await show(
        makeSystemHealth({
          bridges: [
            {
              project: 'presale',
              bridge: 'figma',
              port: null,
              state: 'failed',
              error: "HostBridge 'figma': bind on 127.0.0.1:0 failed",
            },
          ],
        })
      );

      const row = el('health-bridge-presale-figma') as HTMLElement;
      expect(row.querySelector('[data-testid="health-bridge-port"]')?.textContent?.trim()).toBe('');
      expect(text('health-bridge-presale-figma')).toContain('failed');
      expect(text('health-bridge-presale-figma')).toContain(
        "HostBridge 'figma': bind on 127.0.0.1:0 failed"
      );
    });

    it('omits the table when no bridge exists', async () => {
      await show(makeSystemHealth({ bridges: [] }));

      expect(el('health-bridges')).toBeNull();
    });
  });

  describe('filter', () => {
    const attentionReport = (): SystemHealthReport =>
      makeSystemHealth({
        projects: [
          projectWith('quiet'),
          projectWith('loud', {
            services: [makeServiceIn('claude', 'exited'), makeService('mcp-hub')],
          }),
        ],
      });

    it('lists every project and service by default', async () => {
      await show(attentionReport());

      expect(el('health-project-quiet')).not.toBeNull();
      expect(el('health-service-loud-mcp-hub')).not.toBeNull();
      expect(el('health-filter-all')?.getAttribute('aria-pressed')).toBe('true');
    });

    it('Needs attention leaves only the services that ended or wait for a restart', async () => {
      await show(attentionReport());

      await click('health-filter-attention');

      expect(el('health-project-quiet')).toBeNull();
      expect(el('health-service-loud-claude')).not.toBeNull();
      expect(el('health-service-loud-mcp-hub')).toBeNull();
      expect(el('health-filter-attention')?.getAttribute('aria-pressed')).toBe('true');
    });

    it('says so when nothing needs attention', async () => {
      await show();

      await click('health-filter-attention');

      expect(text('health-no-projects')).toBe('No service needs attention.');
    });
  });

  describe('collapsing a project', () => {
    it('hides and shows the service rows', async () => {
      await show();
      const toggle = el('health-toggle-test') as HTMLButtonElement;
      expect(toggle.getAttribute('aria-expanded')).toBe('true');

      await click('health-toggle-test');
      expect(el('health-service-test-claude')).toBeNull();
      expect(toggle.getAttribute('aria-expanded')).toBe('false');

      await click('health-toggle-test');
      expect(el('health-service-test-claude')).not.toBeNull();
    });
  });

  describe('memory', () => {
    const GB = 1024 ** 3;
    const MB = 1024 ** 2;
    const withMemory = (
      overrides: Partial<SystemHealthReport['memory']> = {},
      projects = [
        projectWith('test', {
          services: [
            makeService('claude', { memory: { used: 2 * GB, limit: 14 * GB } }),
            makeService('mcp-hub', { memory: { used: 256 * MB, limit: 512 * MB } }),
          ],
        }),
      ]
    ): SystemHealthReport => {
      const base = makeSystemHealth({ projects });
      return { ...base, memory: { ...base.memory, ...overrides } };
    };

    const memoryLines = (): string[] =>
      Array.from(
        fixture.nativeElement.querySelectorAll('[data-testid="health-memory-lines"] > div')
      ).map((line) =>
        Array.from((line as HTMLElement).children)
          .map((part) => part.textContent?.trim())
          .join(' ')
      );

    describe('service rows', () => {
      it('shows used and limit with a bar', async () => {
        await show(withMemory());

        expect(text('health-service-test-claude')).toContain('2.0 GB / 14.0 GB');
        expect(
          el('health-service-test-claude')
            ?.querySelector('[data-testid="health-service-memory"] i')
            ?.getAttribute('style')
        ).toContain('width: 14%');
      });

      it('says not running for a stopped service', async () => {
        const stopped = makeServiceIn('mcp-hub', 'stopped');
        await show(
          withMemory({}, [projectWith('test', { services: [makeService('claude'), stopped] })])
        );

        expect(text('health-service-test-mcp-hub')).toContain('not running');
      });

      it('says memory unknown for a running service without a reading', async () => {
        await show(withMemory({}, [projectWith('test')]));

        expect(text('health-service-test-claude')).toContain('memory unknown');
      });

      it('shows a service from 80% of its limit in orange with its percent', async () => {
        await show(
          withMemory({}, [
            projectWith('test', {
              services: [makeService('claude', { memory: { used: 82, limit: 100 } })],
            }),
          ])
        );

        const row = el('health-service-test-claude') as HTMLElement;
        expect(row.querySelector('.dot')?.getAttribute('style')).toContain('var(--amber)');
        expect(text('health-service-test-claude')).toContain('82%');
      });

      it('keeps a service below 80% of its limit green', async () => {
        await show(
          withMemory({}, [
            projectWith('test', {
              services: [makeService('claude', { memory: { used: 79, limit: 100 } })],
            }),
          ])
        );

        const row = el('health-service-test-claude') as HTMLElement;
        expect(row.querySelector('.dot')?.getAttribute('style')).toContain('var(--green)');
        expect(text('health-service-test-claude')).not.toContain('79%');
      });
    });

    describe('project header', () => {
      it('shows the sum of the memory of its services', async () => {
        await show(withMemory());

        expect(text('health-project-test')).toContain('2.3 GB RAM');
      });

      it('shows no sum when no service reports memory', async () => {
        await show(withMemory({}, [projectWith('test')]));

        expect(el('health-project-memory')).toBeNull();
      });

      it('uses the colour of the project in the panel bar', async () => {
        const a = makeService('claude', { memory: { used: GB, limit: 14 * GB } });
        const b = makeService('claude', { memory: { used: GB, limit: 14 * GB } });
        await show(
          withMemory({}, [
            projectWith('one', { services: [a] }),
            projectWith('two', { services: [b] }),
          ])
        );

        const chips = fixture.nativeElement.querySelectorAll(
          '[data-testid="health-project-memory"] .dot'
        );
        const bar = el('health-memory-bar')?.querySelectorAll('i') as NodeListOf<HTMLElement>;
        expect(chips[0].style.background).toBe(bar[0].style.background);
        expect(chips[1].style.background).toBe(bar[1].style.background);
        expect(chips[0].style.background).not.toBe(chips[1].style.background);
      });
    });

    describe('panel', () => {
      it('shows use of the VM with its percent, the split and the free space', async () => {
        await show(withMemory({ vm_used: 4 * GB, vm_allocated: 8 * GB }));

        expect(text('health-memory-title')).toBe('4.0 GB of 8.0 GB used in the VM 50%');
        expect(text('health-memory-legend')).toContain('test 2.3 GB');
        expect(text('health-memory-legend')).toContain('VM system and cache 1.8 GB');
        expect(text('health-memory-legend')).toContain('free 4.0 GB');
        expect(el('health-memory-warning')).toBeNull();
      });

      it('shows host RAM, the VM allocation and the memory of Desktop and mcp-os', async () => {
        await show(withMemory());

        expect(memoryLines()).toContain('Host RAM 16.0 GB');
        expect(memoryLines()).toContain('VM allocation 8.0 GB');
        expect(memoryLines()).toContain('Speedwave on the host Desktop 256.0 MB · mcp-os 64.0 MB');
      });

      it('explains the memory the VM process holds on the host', async () => {
        await show(withMemory({ vm_host_resident: 3 * GB }));

        expect(text('health-memory-vm-process')).toContain('holds 3.0 GB');
        expect(text('health-memory-vm-process')).toContain('does not hand freed memory back');
      });

      it('hides the VM process line when the host reading is missing', async () => {
        await show(withMemory({ vm_host_resident: null }));

        expect(el('health-memory-vm-process')).toBeNull();
      });

      it('warns from 85% of the VM allocation', async () => {
        await show(withMemory({ vm_used: 7 * GB, vm_allocated: 8 * GB }));

        expect(text('health-memory-warning')).toBe('VM memory nearly full');
        expect(el('health-vm')?.querySelector('.dot')?.getAttribute('style')).toContain(
          'var(--amber)'
        );
      });

      it('does not warn below 85% of the VM allocation', async () => {
        await show(withMemory({ vm_used: 6.5 * GB, vm_allocated: 8 * GB }));

        expect(el('health-memory-warning')).toBeNull();
        expect(el('health-vm')?.querySelector('.dot')?.getAttribute('style')).toContain(
          'var(--green)'
        );
      });
    });

    describe('host section', () => {
      it('shows the VM allocation and use and the memory of mcp-os', async () => {
        await show(withMemory());

        expect(text('health-vm')).toContain('Lima · 8.0 GB · 2.0 GB used');
        expect(text('health-mcpos')).toContain('64.0 MB');
      });

      it('shows no memory number on the PII NER detector and the IDE Bridge', async () => {
        await show(withMemory());

        expect(text('health-pii-ner')).not.toMatch(/\d+(\.\d)? (MB|GB)/);
        expect(text('health-bridge')).not.toMatch(/\d+(\.\d)? (MB|GB)/);
      });
    });

    describe('warnings', () => {
      const hotReport = (): SystemHealthReport =>
        withMemory({}, [
          projectWith('quiet'),
          projectWith('hot', {
            services: [
              makeService('claude', { memory: { used: 90, limit: 100 } }),
              makeService('mcp-hub', { memory: { used: 10, limit: 100 } }),
            ],
          }),
        ]);

      it('Needs attention shows a service near its limit and hides the rest', async () => {
        await show(hotReport());

        await click('health-filter-attention');

        expect(el('health-project-quiet')).toBeNull();
        expect(el('health-service-hot-claude')).not.toBeNull();
        expect(el('health-service-hot-mcp-hub')).toBeNull();
      });

      it('names a service near its limit in the summary', async () => {
        await show(hotReport());

        expect(text('health-summary-text')).toBe('1 service near the memory limit');
      });

      it('says the VM memory is the reason when no service needs attention', async () => {
        await show(withMemory({ vm_used: 7 * GB, vm_allocated: 8 * GB }));

        await click('health-filter-attention');

        expect(text('health-no-projects')).toBe(
          'No service needs attention. VM memory is nearly full.'
        );
      });

      it('names the VM in the summary', async () => {
        await show(withMemory({ vm_used: 7 * GB, vm_allocated: 8 * GB }));

        expect(text('health-summary-text')).toBe('VM memory nearly full');
      });
    });

    describe('reading failed', () => {
      const failed = (): SystemHealthReport =>
        withMemory(
          {
            read_error: 'nerdctl stats: exit status 1',
            vm_used: null,
            vm_host_resident: null,
          },
          [
            projectWith('test', {
              services: [makeService('claude'), makeServiceIn('mcp-hub', 'exited')],
            }),
          ]
        );

      it('shows the unavailable panel with the message, host RAM and the VM allocation', async () => {
        await show(failed());

        expect(text('health-memory-title')).toBe('Memory usage unavailable');
        expect(text('health-memory-error')).toBe('nerdctl stats: exit status 1');
        expect(memoryLines()).toContain('Host RAM 16.0 GB');
        expect(memoryLines()).toContain('VM allocation 8.0 GB');
        expect(el('health-memory-bar')).toBeNull();
        expect(el('health-memory-vm-process')).toBeNull();
      });

      it('keeps the service states and shows memory unknown in the running rows', async () => {
        await show(failed());

        expect(text('health-service-test-claude')).toContain('running');
        expect(text('health-service-test-claude')).toContain('memory unknown');
        expect(text('health-service-test-mcp-hub')).toContain('exited (code 137)');
        expect(el('health-restart-test-claude')).not.toBeNull();
        expect(el('health-read-error')).toBeNull();
      });

      it('does not count memory warnings', async () => {
        const report = failed();
        await show({
          ...report,
          memory: { ...report.memory, vm_used: 90, vm_allocated: 100 },
        });

        expect(text('health-summary-text')).toBe('1 service ended unexpectedly');
        expect(el('health-memory-warning')).toBeNull();
        expect(el('health-vm')?.querySelector('.dot')?.getAttribute('style')).toContain(
          'var(--green)'
        );
      });

      it('shows the unavailable panel and unknown usage in the VM row when the whole stack read failed', async () => {
        const report = withMemory(
          {
            read_error: 'nerdctl ps timed out',
            vm_used: null,
            vm_allocated: null,
            vm_host_resident: null,
          },
          []
        );
        await show({ ...report, read_error: 'nerdctl ps timed out' });

        expect(text('health-memory-title')).toBe('Memory usage unavailable');
        expect(text('health-memory-error')).toBe('nerdctl ps timed out');
        expect(memoryLines()).toEqual(['Host RAM 16.0 GB']);
        expect(text('health-vm')).toContain('Lima · usage unknown');
      });
    });

    describe('whole stack read failed with projects from the last read', () => {
      it('keeps the services, shows their memory as unknown and counts no memory warning', async () => {
        const report = withMemory(
          { read_error: 'nerdctl ps timed out', vm_used: null, vm_allocated: null },
          [
            projectWith('test', {
              services: [makeService('claude'), makeService('mcp-hub')],
            }),
          ]
        );
        await show({ ...report, read_error: 'nerdctl ps timed out' });

        expect(text('health-service-test-claude')).toContain('memory unknown');
        expect(text('health-service-test-mcp-hub')).toContain('memory unknown');
        expect(text('health-summary-text')).toBe('The containers could not be read');
        expect(el('health-memory-warning')).toBeNull();
      });

      it('says the containers could not be read even when a service still carries a hot reading', async () => {
        const report = withMemory({}, [
          projectWith('test', {
            services: [makeService('claude', { memory: { used: 99, limit: 100 } })],
          }),
        ]);
        await show({ ...report, read_error: 'nerdctl ps timed out' });

        expect(text('health-summary-text')).toBe('The containers could not be read');
      });
    });

    describe('VM stopped', () => {
      it('shows the panel with host RAM and no VM figures', async () => {
        const stopped = withMemory(
          { vm_used: null, vm_allocated: null, vm_host_resident: null },
          []
        );
        await show({ ...stopped, vm: { running: false, vm_type: 'Lima' } });

        expect(text('health-memory-title')).toBe('The VM is not running');
        expect(memoryLines()).toContain('Host RAM 16.0 GB');
        expect(el('health-memory-bar')).toBeNull();
        expect(text('health-vm')).toContain('Lima');
        expect(text('health-vm')).not.toContain('usage unknown');
      });
    });
  });
});

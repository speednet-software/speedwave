import { describe, it, expect, beforeEach, afterEach } from 'vitest';
import { ComponentFixture, TestBed } from '@angular/core/testing';
import { IdeBridgeComponent } from './ide-bridge.component';
import { TauriService } from '../../services/tauri.service';
import { MockTauriService } from '../../testing/mock-tauri.service';
import { makeSystemHealth } from '../../testing/health-report';
import type { BridgeHealth, DetectedIde, SystemHealthReport } from '../../models/health';

const SAME_FOLDER_NOTE = '(suggested, same folder as project)';

function window(overrides: Partial<DetectedIde> = {}): DetectedIde {
  return {
    ide_name: 'Visual Studio Code',
    port: 53218,
    ws_url: null,
    workspace_folders: ['/Users/m/code/alpha'],
    suggested: false,
    used_by: null,
    ...overrides,
  };
}

function bridgeRow(overrides: Partial<BridgeHealth> = {}): BridgeHealth {
  return {
    project: 'alpha',
    bridge: 'ide',
    port: 52811,
    state: 'listening',
    error: null,
    ...overrides,
  };
}

describe('IdeBridgeComponent', () => {
  let fixture: ComponentFixture<IdeBridgeComponent>;
  let mockTauri: MockTauriService;
  let detected: DetectedIde[];
  let selected: { ide_name: string; port: number } | null;
  let report: SystemHealthReport;
  let calls: { name: string; args: unknown }[];

  beforeEach(async () => {
    detected = [];
    selected = null;
    report = makeSystemHealth();
    calls = [];
    mockTauri = new MockTauriService();
    mockTauri.invokeHandler = async (cmd: string, args?: Record<string, unknown>) => {
      calls.push({ name: cmd, args });
      if (cmd === 'list_available_ides') return detected;
      if (cmd === 'get_selected_ide') return selected;
      if (cmd === 'get_system_health') return report;
      return undefined;
    };
    await TestBed.configureTestingModule({
      imports: [IdeBridgeComponent],
      providers: [{ provide: TauriService, useValue: mockTauri }],
    }).compileComponents();
    fixture = TestBed.createComponent(IdeBridgeComponent);
    fixture.componentRef.setInput('project', 'alpha');
  });

  afterEach(() => {
    fixture.destroy();
  });

  async function show(): Promise<void> {
    fixture.detectChanges();
    await fixture.whenStable();
    await new Promise((resolve) => setTimeout(resolve, 0));
    await new Promise((resolve) => setTimeout(resolve, 0));
    fixture.detectChanges();
  }

  const el = (id: string): HTMLElement | null =>
    fixture.nativeElement.querySelector(`[data-testid="${id}"]`);
  const all = (id: string): HTMLElement[] =>
    Array.from(fixture.nativeElement.querySelectorAll(`[data-testid="${id}"]`));
  const text = (id: string): string => el(id)?.textContent?.replace(/\s+/g, ' ').trim() ?? '';
  const callsOf = (name: string): { name: string; args: unknown }[] =>
    calls.filter((c) => c.name === name);
  const click = async (target: HTMLElement | null): Promise<void> => {
    target?.click();
    await fixture.whenStable();
    await new Promise((resolve) => setTimeout(resolve, 0));
    fixture.detectChanges();
  };

  it('asks for the detected windows and the selection of its own project', async () => {
    await show();

    expect(callsOf('list_available_ides')[0].args).toEqual({ project: 'alpha' });
    expect(callsOf('get_selected_ide')[0].args).toEqual({ project: 'alpha' });
  });

  it('shows Not connected for a project without a selected window', async () => {
    detected = [window({ suggested: true })];
    await show();

    expect(text('ide-state')).toBe('Not connected');
    expect(callsOf('select_ide')).toHaveLength(0);
  });

  it('does not connect a suggested window by itself', async () => {
    detected = [window({ suggested: true })];
    await show();
    mockTauri.dispatchEvent('ide_bridge_event', {
      project: 'alpha',
      kind: 'connected',
      detail: 'x',
    });
    await show();

    expect(callsOf('select_ide')).toHaveLength(0);
    expect(text('ide-state')).toBe('Not connected');
  });

  it('lists the windows with the suggestion and used-by notes', async () => {
    detected = [
      window({ suggested: true }),
      window({
        ide_name: 'IntelliJ IDEA',
        port: 63342,
        workspace_folders: ['/Users/m/code/beta'],
        used_by: 'beta',
      }),
      window({ ide_name: 'Cursor', port: 4000 }),
    ];
    await show();

    const rows = all('ide-row');
    expect(rows).toHaveLength(3);
    expect(rows[0].textContent).toContain(SAME_FOLDER_NOTE);
    expect(rows[0].textContent).not.toContain('used by');
    expect(rows[1].textContent).toContain('used by beta');
    expect(rows[1].textContent).not.toContain(SAME_FOLDER_NOTE);
    expect(rows[2].textContent).not.toContain('used by');
    expect(rows[2].textContent).not.toContain(SAME_FOLDER_NOTE);
  });

  it('shows a message when no window is detected', async () => {
    await show();

    expect(text('no-data')).toContain('No IDE detected');
  });

  it('connects the picked window to its project without a takeover', async () => {
    detected = [window({ suggested: true })];
    await show();

    await click(el('connect-btn'));

    expect(callsOf('select_ide')[0].args).toEqual({
      project: 'alpha',
      ideName: 'Visual Studio Code',
      port: 53218,
      takeOver: false,
    });
    expect(el('disconnect-btn')).not.toBeNull();
    expect(el('connect-btn')).toBeNull();
  });

  it('asks before moving a window that another project uses', async () => {
    detected = [window({ ide_name: 'IntelliJ IDEA', port: 63342, used_by: 'beta' })];
    await show();

    await click(el('connect-btn'));

    expect(callsOf('select_ide')).toHaveLength(0);
    const overlay = document.querySelector('[data-testid="ide-move-confirm"]');
    expect(overlay?.textContent).toContain(
      'Move this IDE window from beta to alpha? Tabs of beta lose the IDE connection.'
    );
    expect(document.querySelector('[data-testid="ide-move-ok"]')?.textContent).toContain('Move');
    expect(document.querySelector('[data-testid="ide-move-cancel"]')?.textContent).toContain(
      'Cancel'
    );
  });

  it('moves the window with a takeover after Move', async () => {
    detected = [window({ ide_name: 'IntelliJ IDEA', port: 63342, used_by: 'beta' })];
    await show();
    await click(el('connect-btn'));

    await click(document.querySelector('[data-testid="ide-move-ok"]'));

    expect(callsOf('select_ide')[0].args).toEqual({
      project: 'alpha',
      ideName: 'IntelliJ IDEA',
      port: 63342,
      takeOver: true,
    });
    expect(document.querySelector('[data-testid="ide-move-confirm"]')).toBeNull();
  });

  it('does nothing after Cancel', async () => {
    detected = [window({ ide_name: 'IntelliJ IDEA', port: 63342, used_by: 'beta' })];
    await show();
    await click(el('connect-btn'));

    await click(document.querySelector('[data-testid="ide-move-cancel"]'));

    expect(callsOf('select_ide')).toHaveLength(0);
    expect(document.querySelector('[data-testid="ide-move-confirm"]')).toBeNull();
    expect(text('ide-state')).toBe('Not connected');
  });

  it('shows the backend error when connecting fails', async () => {
    detected = [window()];
    await show();
    const handler = mockTauri.invokeHandler;
    mockTauri.invokeHandler = async (cmd, args) => {
      if (cmd === 'select_ide') throw "IDE on port 53218 is used by project 'beta'";
      return handler(cmd, args);
    };

    await click(el('connect-btn'));

    expect(text('error-banner')).toContain("IDE on port 53218 is used by project 'beta'");
    expect(text('ide-state')).toBe('Not connected');
  });

  it('refuses a window without a port', async () => {
    detected = [window({ port: null })];
    await show();

    await click(el('connect-btn'));

    expect(callsOf('select_ide')).toHaveLength(0);
    expect(text('error-banner')).toContain('has no port');
  });

  it('disconnects only its own project', async () => {
    selected = { ide_name: 'Visual Studio Code', port: 53218 };
    detected = [window()];
    await show();

    await click(el('disconnect-btn'));

    expect(callsOf('disconnect_ide')[0].args).toEqual({ project: 'alpha' });
    expect(el('connect-btn')).not.toBeNull();
    expect(text('ide-state')).toBe('Not connected');
  });

  it('shows the error when disconnecting fails', async () => {
    selected = { ide_name: 'Visual Studio Code', port: 53218 };
    detected = [window()];
    await show();
    const handler = mockTauri.invokeHandler;
    mockTauri.invokeHandler = async (cmd, args) => {
      if (cmd === 'disconnect_ide') throw new Error('config write failed');
      return handler(cmd, args);
    };

    await click(el('disconnect-btn'));

    expect(text('error-banner')).toContain('Failed to disconnect');
    expect(el('disconnect-btn')).not.toBeNull();
  });

  describe('state line', () => {
    beforeEach(() => {
      selected = { ide_name: 'Visual Studio Code', port: 53218 };
      detected = [window()];
    });

    it('shows Connected with the IDE name when the bridge is connected', async () => {
      report = makeSystemHealth({ bridges: [bridgeRow({ state: 'connected' })] });
      await show();

      expect(text('ide-state')).toBe('Connected: Visual Studio Code');
    });

    it('shows Waiting for IDE when the bridge listens without a live window', async () => {
      report = makeSystemHealth({ bridges: [bridgeRow({ state: 'listening' })] });
      await show();

      expect(text('ide-state')).toBe('Waiting for IDE');
    });

    it('shows the bridge port of its own project from System Health', async () => {
      report = makeSystemHealth({
        bridges: [
          bridgeRow({ project: 'beta', port: 52999 }),
          bridgeRow({ project: 'alpha', port: 52811 }),
          bridgeRow({ project: 'alpha', bridge: 'figma-export', port: 52100 }),
        ],
      });
      await show();

      expect(text('ide-bridge-port')).toBe('Bridge port: 52811 (assigned at project start)');
    });

    it('omits the port line while the project has no running bridge', async () => {
      await show();

      expect(el('ide-bridge-port')).toBeNull();
    });
  });

  describe('events', () => {
    it('shows the event of its own project', async () => {
      await show();

      mockTauri.dispatchEvent('ide_bridge_event', {
        project: 'alpha',
        kind: 'openFile',
        detail: '/src/main.rs',
      });
      await show();

      expect(text('event-banner')).toBe('openFile: /src/main.rs');
    });

    it('ignores the events of other projects', async () => {
      await show();

      mockTauri.dispatchEvent('ide_bridge_event', {
        project: 'beta',
        kind: 'openFile',
        detail: '/src/main.rs',
      });
      await show();

      expect(el('event-banner')).toBeNull();
    });

    it('stops listening when destroyed', async () => {
      await show();
      expect(mockTauri.listenHandlers['ide_bridge_event']).toBeDefined();

      fixture.destroy();

      expect(mockTauri.listenHandlers['ide_bridge_event']).toBeUndefined();
    });
  });

  it('reloads the windows and the selection when the project input changes', async () => {
    await show();
    selected = { ide_name: 'Cursor', port: 4000 };
    detected = [window({ ide_name: 'Cursor', port: 4000 })];

    fixture.componentRef.setInput('project', 'beta');
    await show();

    expect(callsOf('list_available_ides').at(-1)?.args).toEqual({ project: 'beta' });
    expect(callsOf('get_selected_ide').at(-1)?.args).toEqual({ project: 'beta' });
    expect(el('disconnect-btn')).not.toBeNull();
  });

  it('lets a read-only project select and disconnect', async () => {
    detected = [window()];
    await show();

    expect((el('connect-btn') as HTMLButtonElement).disabled).toBe(false);
    await click(el('connect-btn'));
    expect((el('disconnect-btn') as HTMLButtonElement).disabled).toBe(false);
    await click(el('disconnect-btn'));

    expect(callsOf('disconnect_ide')).toHaveLength(1);
  });
});

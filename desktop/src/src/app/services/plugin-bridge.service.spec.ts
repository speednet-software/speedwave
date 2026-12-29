import { describe, it, expect, beforeEach } from 'vitest';
import { TestBed } from '@angular/core/testing';
import { PluginBridgeService } from './plugin-bridge.service';
import { TauriService } from './tauri.service';
import { LoggerService } from './logger.service';
import { MockTauriService } from '../testing/mock-tauri.service';
import type { PluginBridgeStatus } from '../models/plugin';
import { makeMockLogger } from '../testing/mock-logger';

const SLUG = 'example-plugin';
const PROJECT = 'resql';

type RunningSnapshot = Extract<PluginBridgeStatus, { running: true }>;

function snapshot(overrides: Partial<RunningSnapshot> = {}): PluginBridgeStatus {
  return {
    project: PROJECT,
    slug: SLUG,
    running: true,
    port: 60123,
    paired: false,
    partner_connected: false,
    display_name: 'Example Plugin Bridge',
    ...overrides,
  };
}

describe('PluginBridgeService', () => {
  let service: PluginBridgeService;
  let mockTauri: MockTauriService;
  let mockLogger: ReturnType<typeof makeMockLogger>;
  let invokeCount: Record<string, number>;
  let lastSnapshot: PluginBridgeStatus;

  beforeEach(() => {
    invokeCount = {};
    lastSnapshot = snapshot();
    mockTauri = new MockTauriService();
    mockLogger = makeMockLogger();
    mockTauri.invokeHandler = async (cmd: string) => {
      invokeCount[cmd] = (invokeCount[cmd] ?? 0) + 1;
      if (cmd === 'plugin_bridge_get_status') return lastSnapshot;
      if (cmd === 'plugin_bridge_get_credentials') {
        const port = lastSnapshot.running ? lastSnapshot.port : 0;
        return {
          project: PROJECT,
          slug: SLUG,
          url: `ws://127.0.0.1:${port}/`,
          token: 'uuid-token',
        };
      }
      return undefined;
    };
    TestBed.configureTestingModule({
      providers: [
        PluginBridgeService,
        { provide: TauriService, useValue: mockTauri },
        { provide: LoggerService, useValue: mockLogger },
      ],
    });
    service = TestBed.inject(PluginBridgeService);
  });

  it('returns the same signal for repeated status() calls on the same slug', () => {
    const a = service.status(PROJECT, SLUG);
    const b = service.status(PROJECT, SLUG);
    expect(a).toBe(b);
  });

  it('populates the signal after refresh()', async () => {
    await service.refresh(PROJECT, SLUG);
    const status = service.status(PROJECT, SLUG)();
    expect(status).toMatchObject({ project: PROJECT, slug: SLUG, running: true, port: 60123 });
  });

  it('subscribes to plugin_bridge_event exactly once across multiple refresh() calls', async () => {
    await service.refresh(PROJECT, SLUG);
    await service.refresh(PROJECT, SLUG);
    await service.refresh(PROJECT, SLUG);
    expect(Object.keys(mockTauri.listenHandlers)).toEqual(['plugin_bridge_event']);
  });

  it('flips paired and partner_connected to true on paired event', async () => {
    await service.refresh(PROJECT, SLUG);
    mockTauri.dispatchEvent('plugin_bridge_event', {
      project: PROJECT,
      slug: SLUG,
      kind: 'paired',
    });
    const status = service.status(PROJECT, SLUG)();
    expect(status?.running && status.paired).toBe(true);
    expect(status?.running && status.partner_connected).toBe(true);
  });

  it('flips only partner_connected on slot_occupied event', async () => {
    await service.refresh(PROJECT, SLUG);
    mockTauri.dispatchEvent('plugin_bridge_event', {
      project: PROJECT,
      slug: SLUG,
      kind: 'slot_occupied',
    });
    const status = service.status(PROJECT, SLUG)();
    expect(status?.running && status.partner_connected).toBe(true);
    expect(status?.running && status.paired).toBe(false);
  });

  it('resets paired and partner_connected on disconnected event', async () => {
    lastSnapshot = snapshot({ paired: true, partner_connected: true });
    await service.refresh(PROJECT, SLUG);
    mockTauri.dispatchEvent('plugin_bridge_event', {
      project: PROJECT,
      slug: SLUG,
      kind: 'disconnected',
    });
    const status = service.status(PROJECT, SLUG)();
    expect(status?.running && status.paired).toBe(false);
    expect(status?.running && status.partner_connected).toBe(false);
  });

  it('returns credentials from plugin_bridge_get_credentials', async () => {
    const creds = await service.credentials(PROJECT, SLUG);
    expect(creds).toEqual({
      project: PROJECT,
      slug: SLUG,
      url: 'ws://127.0.0.1:60123/',
      token: 'uuid-token',
    });
  });

  it('keeps the status of each project apart for one plugin', async () => {
    await service.refresh(PROJECT, SLUG);
    lastSnapshot = snapshot({ project: 'speedwave', port: 60999 });
    await service.refresh('speedwave', SLUG);

    mockTauri.dispatchEvent('plugin_bridge_event', {
      project: 'speedwave',
      slug: SLUG,
      kind: 'paired',
    });

    const resql = service.status(PROJECT, SLUG)();
    const speedwave = service.status('speedwave', SLUG)();
    expect(resql?.running && resql.paired).toBe(false);
    expect(speedwave?.running && speedwave.paired).toBe(true);
  });

  it('shows the error of a bridge that could not open a port', async () => {
    lastSnapshot = {
      project: PROJECT,
      slug: SLUG,
      running: false,
      error: "HostBridge 'figma': bind on 127.0.0.1:0 failed",
    };
    await service.refresh(PROJECT, SLUG);
    expect(service.status(PROJECT, SLUG)()).toEqual(lastSnapshot);
  });

  it('does not throw when an event arrives for an unknown slug', async () => {
    await service.refresh(PROJECT, SLUG);
    expect(() =>
      mockTauri.dispatchEvent('plugin_bridge_event', {
        project: PROJECT,
        slug: 'other',
        kind: 'paired',
      })
    ).not.toThrow();
  });

  it('logs (via LoggerService, not console) when an event arrives for an unknown slug', async () => {
    await service.refresh(PROJECT, SLUG);
    mockTauri.dispatchEvent('plugin_bridge_event', {
      project: PROJECT,
      slug: 'other',
      kind: 'paired',
    });
    expect(mockLogger.warn).toHaveBeenCalledWith(
      expect.stringContaining('dropped paired for unknown slug other of project resql')
    );
  });
});

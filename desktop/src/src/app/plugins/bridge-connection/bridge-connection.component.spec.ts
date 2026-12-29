import { describe, it, expect, beforeEach, vi } from 'vitest';
import { ComponentFixture, TestBed } from '@angular/core/testing';
import { signal } from '@angular/core';
import { BridgeConnectionComponent } from './bridge-connection.component';
import { PluginBridgeService } from '../../services/plugin-bridge.service';
import type { PluginBridgeStatus, PluginBridgeCredentials } from '../../models/plugin';

const SLUG = 'example-plugin';
const PROJECT = 'resql';

function running(
  overrides: Partial<Extract<PluginBridgeStatus, { running: true }>> = {}
): PluginBridgeStatus {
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

describe('BridgeConnectionComponent', () => {
  let fixture: ComponentFixture<BridgeConnectionComponent>;
  let statusSig: ReturnType<typeof signal<PluginBridgeStatus | null>>;
  let serviceStub: {
    status: ReturnType<typeof vi.fn>;
    refresh: ReturnType<typeof vi.fn>;
    credentials: ReturnType<typeof vi.fn>;
  };
  let creds: PluginBridgeCredentials;

  beforeEach(() => {
    statusSig = signal<PluginBridgeStatus | null>(null);
    creds = { project: PROJECT, slug: SLUG, url: 'ws://127.0.0.1:60123/', token: 'uuid-token' };
    serviceStub = {
      status: vi.fn().mockReturnValue(statusSig.asReadonly()),
      refresh: vi.fn().mockResolvedValue(undefined),
      credentials: vi.fn().mockResolvedValue(creds),
    };
    TestBed.configureTestingModule({
      imports: [BridgeConnectionComponent],
      providers: [{ provide: PluginBridgeService, useValue: serviceStub }],
    });
    fixture = TestBed.createComponent(BridgeConnectionComponent);
    fixture.componentRef.setInput('project', PROJECT);
    fixture.componentRef.setInput('slug', SLUG);
  });

  it('shows "waiting for connection" + muted dot when status is null', async () => {
    await fixture.whenStable();
    fixture.detectChanges();
    const cmp = fixture.componentInstance;
    expect(cmp.statusLabel()).toBe('waiting for connection');
    expect(cmp.dotColor()).toBe('var(--ink-mute)');
  });

  it('shows accent dot + companion label when only partner_connected', async () => {
    statusSig.set(running({ partner_connected: true }));
    await fixture.whenStable();
    fixture.detectChanges();
    const cmp = fixture.componentInstance;
    expect(cmp.dotColor()).toBe('var(--accent)');
    expect(cmp.statusLabel()).toBe('companion connected, waiting for worker call');
  });

  it('shows green dot + connected label when paired', async () => {
    statusSig.set(running({ paired: true, partner_connected: true }));
    await fixture.whenStable();
    fixture.detectChanges();
    const cmp = fixture.componentInstance;
    expect(cmp.dotColor()).toBe('var(--green)');
    expect(cmp.statusLabel()).toBe('connected');
  });

  async function load(): Promise<void> {
    fixture.detectChanges();
    await fixture.whenStable();
  }

  it('populates url and token when the card is shown', async () => {
    const cmp = fixture.componentInstance;
    await load();
    expect(serviceStub.refresh).toHaveBeenCalledWith(PROJECT, SLUG);
    expect(serviceStub.credentials).toHaveBeenCalledWith(PROJECT, SLUG);
    expect(cmp.url()).toBe('ws://127.0.0.1:60123/');
    expect(cmp.token()).toBe('uuid-token');
    expect(cmp.error()).toBeNull();
  });

  it('surfaces a "Bridge unavailable" message on credentials fetch failure', async () => {
    serviceStub.credentials.mockRejectedValueOnce(new Error('boom'));
    const cmp = fixture.componentInstance;
    await load();
    expect(cmp.error()).toBe('Bridge unavailable: boom');
  });

  it('loads the address and token of the new project when the project changes', async () => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, 'clipboard', {
      configurable: true,
      value: { writeText },
    });
    const cmp = fixture.componentInstance;
    await load();
    serviceStub.credentials.mockResolvedValueOnce({
      project: 'speedwave',
      slug: SLUG,
      url: 'ws://127.0.0.1:60999/',
      token: 'other-token',
    });

    fixture.componentRef.setInput('project', 'speedwave');
    await load();
    await cmp.copy('url');
    await cmp.copy('token');

    expect(serviceStub.refresh).toHaveBeenLastCalledWith('speedwave', SLUG);
    expect(serviceStub.credentials).toHaveBeenLastCalledWith('speedwave', SLUG);
    expect(writeText).toHaveBeenNthCalledWith(1, 'ws://127.0.0.1:60999/');
    expect(writeText).toHaveBeenNthCalledWith(2, 'other-token');
  });

  it('ignores the credentials of a project that is no longer shown', async () => {
    let release: (value: PluginBridgeCredentials) => void = () => undefined;
    serviceStub.credentials.mockReturnValueOnce(
      new Promise<PluginBridgeCredentials>((resolve) => (release = resolve))
    );
    const cmp = fixture.componentInstance;
    fixture.detectChanges();
    await vi.waitFor(() => expect(serviceStub.credentials).toHaveBeenCalledTimes(1));
    serviceStub.credentials.mockResolvedValueOnce({
      project: 'speedwave',
      slug: SLUG,
      url: 'ws://127.0.0.1:60999/',
      token: 'other-token',
    });

    fixture.componentRef.setInput('project', 'speedwave');
    await load();
    release(creds);
    await fixture.whenStable();

    expect(cmp.url()).toBe('ws://127.0.0.1:60999/');
    expect(cmp.token()).toBe('other-token');
  });

  it('toggleReveal flips tokenRevealed', () => {
    const cmp = fixture.componentInstance;
    expect(cmp.tokenRevealed()).toBe(false);
    cmp.toggleReveal();
    expect(cmp.tokenRevealed()).toBe(true);
    cmp.toggleReveal();
    expect(cmp.tokenRevealed()).toBe(false);
  });

  it('copy(url) writes to clipboard and flashes copiedField', async () => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, 'clipboard', {
      configurable: true,
      value: { writeText },
    });
    const cmp = fixture.componentInstance;
    await load();
    await cmp.copy('url');
    expect(writeText).toHaveBeenCalledWith('ws://127.0.0.1:60123/');
    expect(cmp.copiedField()).toBe('url');
  });

  it('copy surfaces an error when clipboard write fails', async () => {
    const writeText = vi.fn().mockRejectedValue(new Error('denied'));
    Object.defineProperty(navigator, 'clipboard', {
      configurable: true,
      value: { writeText },
    });
    const cmp = fixture.componentInstance;
    await load();
    await cmp.copy('token');
    expect(cmp.copyError()).toBe('Could not copy to clipboard');
    expect(cmp.error()).toBeNull();
    expect(cmp.url()).toBe('ws://127.0.0.1:60123/');
    expect(cmp.token()).toBe('uuid-token');
  });

  describe('rendered card', () => {
    const el = (id: string): HTMLElement | null =>
      fixture.nativeElement.querySelector(`[data-testid="${id}"]`);
    const text = (id: string): string => el(id)?.textContent?.replace(/\s+/g, ' ').trim() ?? '';

    async function show(): Promise<void> {
      fixture.detectChanges();
      await new Promise((resolve) => setTimeout(resolve));
      fixture.detectChanges();
    }

    it('shows the address of the project bridge with a Copy button and the two notes', async () => {
      statusSig.set(running());
      await show();

      expect((el('bridge-url-input') as HTMLInputElement).value).toBe('ws://127.0.0.1:60123/');
      expect(text('bridge-url-copy')).toBe('Copy');
      expect(text('bridge-port-note')).toBe(
        'Port assigned when the project starts; it changes after a restart.'
      );
      expect(text('bridge-repaste-note')).toBe(
        'Paste this address into Example Plugin Bridge again after Speedwave restarts.'
      );
    });

    it('shows the waiting state of an unpaired bridge', async () => {
      statusSig.set(running());
      await show();

      expect(text('bridge-status-label')).toBe('waiting for connection');
      expect(el('bridge-port-error')).toBeNull();
    });

    it('shows the connected state of a paired bridge', async () => {
      statusSig.set(running({ paired: true, partner_connected: true }));
      await show();

      expect(text('bridge-status-label')).toBe('connected');
    });

    it('shows the port error without an address and does not ask for credentials', async () => {
      statusSig.set({
        project: PROJECT,
        slug: SLUG,
        running: false,
        error: "HostBridge 'example-plugin': bind on 127.0.0.1:0 failed",
      });
      await show();

      expect(text('bridge-status-label')).toBe('Error: could not open a port');
      expect(text('bridge-port-error')).toBe(
        "HostBridge 'example-plugin': bind on 127.0.0.1:0 failed"
      );
      expect(el('bridge-url-input')).toBeNull();
      expect(el('bridge-repaste-note')).toBeNull();
      expect(serviceStub.credentials).not.toHaveBeenCalled();
    });

    it('writes the address to the clipboard when Copy is pressed', async () => {
      const writeText = vi.fn().mockResolvedValue(undefined);
      Object.defineProperty(navigator, 'clipboard', {
        configurable: true,
        value: { writeText },
      });
      statusSig.set(running());
      await show();

      (el('bridge-url-copy') as HTMLButtonElement).click();
      await fixture.whenStable();
      fixture.detectChanges();

      expect(writeText).toHaveBeenCalledWith('ws://127.0.0.1:60123/');
      expect(text('bridge-url-copy')).toBe('Copied');
    });
  });
});

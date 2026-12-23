import { describe, it, expect, beforeEach } from 'vitest';
import { TestBed } from '@angular/core/testing';
import { BrowserScreenshotsRequestService } from './browser-screenshots-request.service';
import { TauriService } from './tauri.service';
import { MockTauriService } from '../testing/mock-tauri.service';

describe('BrowserScreenshotsRequestService', () => {
  let tauri: MockTauriService;
  let service: BrowserScreenshotsRequestService;

  beforeEach(async () => {
    tauri = new MockTauriService();
    TestBed.configureTestingModule({ providers: [{ provide: TauriService, useValue: tauri }] });
    service = TestBed.inject(BrowserScreenshotsRequestService);
    await Promise.resolve();
  });

  it('holds the latest request until it is dismissed', () => {
    expect(service.request()).toBeNull();
    tauri.dispatchEvent('browser_screenshots_request', {
      project: 'demo',
      origin: 'https://a.example',
    });
    tauri.dispatchEvent('browser_screenshots_request', {
      project: 'demo',
      origin: 'https://b.example',
    });
    expect(service.request()).toEqual({ project: 'demo', origin: 'https://b.example' });
    service.dismiss();
    expect(service.request()).toBeNull();
  });

  it('starts without a request when the backend cannot be listened to', () => {
    TestBed.resetTestingModule();
    TestBed.configureTestingModule({
      providers: [
        {
          provide: TauriService,
          useValue: {
            listen: () => Promise.reject(new Error('no backend')),
          },
        },
      ],
    });
    expect(TestBed.inject(BrowserScreenshotsRequestService).request()).toBeNull();
  });
});

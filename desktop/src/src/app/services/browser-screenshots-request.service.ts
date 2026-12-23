import { Injectable, inject, signal, type Signal } from '@angular/core';
import { TauriService } from './tauri.service';
import {
  BROWSER_SCREENSHOTS_REQUEST_EVENT,
  type BrowserScreenshotsRequest,
} from '../models/browser';

/** The latest request from the browser panel to work from screenshots on a site. */
@Injectable({ providedIn: 'root' })
export class BrowserScreenshotsRequestService {
  private readonly tauri = inject(TauriService);
  private readonly latest = signal<BrowserScreenshotsRequest | null>(null);

  readonly request: Signal<BrowserScreenshotsRequest | null> = this.latest.asReadonly();

  /** Subscribes to the backend's request events. */
  constructor() {
    void this.listen();
  }

  /** Forgets the request. */
  dismiss(): void {
    this.latest.set(null);
  }

  private async listen(): Promise<void> {
    try {
      await this.tauri.listen<BrowserScreenshotsRequest>(
        BROWSER_SCREENSHOTS_REQUEST_EVENT,
        (event) => {
          this.latest.set(event.payload);
        }
      );
    } catch {}
  }
}

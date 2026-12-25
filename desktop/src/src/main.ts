import { bootstrapApplication } from '@angular/platform-browser';
import {
  CSP_NONCE,
  ErrorHandler,
  inject,
  provideAppInitializer,
  provideZonelessChangeDetection,
} from '@angular/core';
import { provideRouter, withInMemoryScrolling } from '@angular/router';
import { AppComponent } from './app/app.component';
import { routes } from './app/app.routes';
import { GlobalErrorHandler } from './app/error-handler';
import { applyPersistedThemeOnStartup } from './app/services/theme.service';
import { BrowserScreenshotsRequestService } from './app/services/browser-screenshots-request.service';

/**
 * Read the nonce Tauri injected into the boot-overlay <style> tag in index.html.
 *  Passing it to CSP_NONCE lets Angular add the same nonce to all component <style> tags.
 */
const tauriNonce = document.getElementById('boot-overlay-style')?.nonce || '';

bootstrapApplication(AppComponent, {
  providers: [
    provideZonelessChangeDetection(),
    provideAppInitializer(applyPersistedThemeOnStartup),
    provideAppInitializer(() => {
      inject(BrowserScreenshotsRequestService);
    }),
    provideRouter(
      routes,
      withInMemoryScrolling({
        anchorScrolling: 'enabled',
        scrollPositionRestoration: 'enabled',
      })
    ),
    { provide: ErrorHandler, useClass: GlobalErrorHandler },
    ...(tauriNonce ? [{ provide: CSP_NONCE, useValue: tauriNonce }] : []),
  ],
}).catch((err) => {
  import('@tauri-apps/plugin-log')
    .then(({ error }) => error(`[Bootstrap] ${String(err)}`))
    .catch(() => {});
});

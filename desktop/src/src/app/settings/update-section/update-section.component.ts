import {
  ChangeDetectionStrategy,
  ChangeDetectorRef,
  Component,
  OnInit,
  inject,
  input,
  output,
} from '@angular/core';
import { CommonModule } from '@angular/common';
import { TauriService } from '../../services/tauri.service';
import {
  checkForUpdate,
  getUpdateSettings,
  installUpdateAndReconcile,
  setUpdateSettings,
} from '../../services/tauri-commands.generated';
import { UpdateProgressService } from '../../services/update-progress.service';
import { UpdateProgressBarComponent } from '../../shared/update-progress-bar.component';
import {
  UPDATE_CHANNELS,
  UpdateChannel,
  UpdateCheckOutcome,
  UpdateSettings,
  newerVersionNoticeText,
  recheckNewerVersion,
} from '../../models/update';

/** Displays app update controls, container update/rollback, and auto-check settings. */
@Component({
  selector: 'app-update-section',
  imports: [CommonModule, UpdateProgressBarComponent],
  changeDetection: ChangeDetectionStrategy.OnPush,
  host: { class: 'block' },
  template: `
    <section id="section-updates" class="border-t border-[var(--line)] pt-6">
      <h2 class="view-title view-title-section text-[var(--ink)]">Updates</h2>
      <div class="mt-3 rounded border border-[var(--line)]">
        <div class="flex items-center justify-between px-4 py-3">
          <div>
            <div class="mono text-[12px] text-[var(--ink)]">
              speedwave {{ currentVersion ? 'v' + currentVersion : '' }}
              @if (currentVersion) {
                · {{ channelLabel() }}
              }
            </div>
            <div class="mono mt-0.5 text-[11px]" [class]="updateStatusClass()">
              {{ updateStatusText() }}
            </div>
            @if (updateProgress.progress(); as progress) {
              <app-update-progress-bar
                class="mt-2"
                [progress]="progress"
                data-testid="settings-update-progress"
              />
            }
          </div>
          <div class="flex flex-wrap items-center gap-2">
            <button
              type="button"
              class="mono rounded border border-[var(--line-strong)] bg-[var(--bg-2)] px-3 py-1 text-[11px] text-[var(--ink)] hover:bg-[var(--bg-3)] disabled:opacity-40 disabled:cursor-not-allowed"
              data-testid="settings-check-update"
              (click)="checkForUpdate()"
              [disabled]="updateChecking || installInFlight()"
            >
              {{ updateChecking ? 'checking...' : 'check now' }}
            </button>
            @if (updateResult === 'available') {
              <button
                type="button"
                class="mono rounded bg-[var(--accent)] px-3 py-1 text-[11px] font-medium text-[var(--on-accent)] hover:opacity-90 disabled:opacity-40 disabled:cursor-not-allowed"
                data-testid="settings-install-update"
                (click)="installUpdate()"
                [disabled]="installInFlight()"
              >
                {{ installInFlight() ? 'installing...' : 'install & restart' }}
              </button>
            }
          </div>
        </div>
        <div class="border-t border-[var(--line)] px-4 py-3">
          <div class="mono mb-2 text-[10px] uppercase tracking-widest text-[var(--ink-mute)]">
            update channel
          </div>
          <div class="grid grid-cols-2 gap-2">
            @for (channel of channels; track channel) {
              <button
                type="button"
                [attr.data-testid]="'settings-channel-' + channel"
                [class.active]="channel === channelLabel()"
                [attr.aria-pressed]="channel === channelLabel()"
                class="theme-card flex items-center gap-3 rounded border border-[var(--line)] bg-[var(--bg-1)] px-3 py-2 text-left hover:border-[var(--line-strong)] disabled:cursor-not-allowed disabled:opacity-40"
                (click)="setChannel(channel)"
                [disabled]="installInFlight()"
              >
                <span class="mono text-[12px] text-[var(--ink)]">{{ channel }}</span>
                <span class="check ml-auto text-[var(--accent)]">&#9679;</span>
              </button>
            }
          </div>
        </div>
        @if (channelLabel() === 'beta') {
          <p
            class="mono border-t border-[var(--line)] px-4 py-3 text-[11px] text-[var(--ink-mute)]"
            data-testid="settings-channel-beta-warning"
          >
            Beta installs every build merged to dev. It may break and comes with no support.
            Switching back to stable keeps the current version until a newer stable release ships.
          </p>
        }
      </div>

      @if (updateInstallError) {
        <p
          class="mono mt-3 rounded border border-red-500/40 bg-red-500/5 px-3 py-2 text-[11px] text-red-300"
        >
          {{ updateInstallError }}
        </p>
      }
      @if (updateInstallNotice) {
        <p
          class="mono mt-3 rounded border border-[var(--line)] px-3 py-2 text-[11px] text-[var(--ink-mute)]"
          data-testid="settings-update-notice"
        >
          {{ updateInstallNotice }}
        </p>
      }
    </section>
  `,
})
export class UpdateSectionComponent implements OnInit {
  readonly activeProject = input<string | null>(null);

  readonly errorOccurred = output<string>();

  protected readonly channels = UPDATE_CHANNELS;

  /** Hard-coded auto-check interval in hours; the UI exposes no toggle or frequency control. */
  private static readonly DEFAULT_INTERVAL_HOURS = 12;

  currentVersion = '';
  /** Always true; auto-check is non-negotiable. */
  updateAutoCheck = true;
  updateIntervalHours = UpdateSectionComponent.DEFAULT_INTERVAL_HOURS;
  /** Loaded channel; `undefined` until settings load. */
  private updateChannel?: UpdateChannel;
  updateChecking = false;
  updateResult: 'none' | 'up-to-date' | 'available' = 'none';
  updateAvailableVersion = '';
  updateInstalling = false;
  updateInstallError = '';
  updateInstallNotice = '';
  error = '';

  private cdr = inject(ChangeDetectorRef);
  private tauri = inject(TauriService);
  protected readonly updateProgress = inject(UpdateProgressService);

  /** Loads current version and update settings on init. */
  ngOnInit(): void {
    this.loadCurrentVersion();
    this.loadUpdateSettings();
  }

  /** Human-readable status line shown under the version label. Maps the four UI states to the mockup's status copy. */
  updateStatusText(): string {
    if (this.updateChecking) return 'checking for updates...';
    if (this.updateResult === 'up-to-date') return '✓ up to date';
    if (this.updateResult === 'available') {
      return '⚠ update available: v' + this.updateAvailableVersion;
    }
    return 'tap "check now" to look for updates';
  }

  /** Tailwind class for the status line: green for up-to-date, amber for available, muted for idle/checking. Returned as single string for [class]="..." binding. */
  updateStatusClass(): string {
    if (this.updateResult === 'up-to-date') return 'text-[var(--green)]';
    if (this.updateResult === 'available') return 'text-[var(--amber)]';
    return 'text-[var(--ink-mute)]';
  }

  protected installInFlight(): boolean {
    return this.updateInstalling || this.updateProgress.progress() !== null;
  }

  /** Current channel for display; missing settings read as `stable`. */
  protected channelLabel(): UpdateChannel {
    return this.updateChannel ?? 'stable';
  }

  private async loadCurrentVersion(): Promise<void> {
    try {
      this.currentVersion = await this.tauri.getVersion();
    } catch {}
    this.cdr.markForCheck();
  }

  private async loadUpdateSettings(): Promise<void> {
    try {
      const settings = await getUpdateSettings<UpdateSettings>(this.tauri);
      this.updateChannel = settings.channel;
      const needsRewrite =
        !settings.auto_check ||
        settings.check_interval_hours !== UpdateSectionComponent.DEFAULT_INTERVAL_HOURS;
      if (needsRewrite) {
        await this.saveUpdateSettings();
      }
    } catch {}
    this.cdr.markForCheck();
  }

  private async saveUpdateSettings(): Promise<void> {
    try {
      const settings: UpdateSettings = {
        auto_check: this.updateAutoCheck,
        check_interval_hours: this.updateIntervalHours,
      };
      if (this.updateChannel !== undefined) {
        settings.channel = this.updateChannel;
      }
      await setUpdateSettings(this.tauri, { settings });
    } catch (e: unknown) {
      this.error = e instanceof Error ? e.message : String(e);
      this.errorOccurred.emit(this.error);
      this.cdr.markForCheck();
    }
  }

  /**
   * Switches the update channel, persists it and immediately checks for updates on the new channel.
   * @param channel - The channel to switch to.
   */
  protected async setChannel(channel: UpdateChannel): Promise<void> {
    if (this.installInFlight() || channel === this.channelLabel()) return;
    this.updateChannel = channel;
    this.cdr.markForCheck();
    await this.saveUpdateSettings();
    await this.checkForUpdate();
  }

  /** Manually checks for available updates. */
  async checkForUpdate(): Promise<void> {
    this.updateChecking = true;
    this.updateResult = 'none';
    this.error = '';
    this.updateInstallNotice = '';
    this.cdr.markForCheck();
    try {
      const outcome = await checkForUpdate<UpdateCheckOutcome>(this.tauri);
      switch (outcome.kind) {
        case 'update_available':
          this.updateResult = 'available';
          this.updateAvailableVersion = outcome.version;
          break;
        case 'up_to_date':
          this.updateResult = 'up-to-date';
          setTimeout(() => {
            this.updateResult = 'none';
            this.cdr.markForCheck();
          }, 3000);
          break;
      }
    } catch (e: unknown) {
      this.error = e instanceof Error ? e.message : String(e);
      this.errorOccurred.emit(this.error);
    }
    this.updateChecking = false;
    this.cdr.markForCheck();
  }

  /** Downloads and installs the available update, then lets the backend restart the app. */
  async installUpdate(): Promise<void> {
    if (!this.updateAvailableVersion || this.installInFlight()) return;
    this.updateInstalling = true;
    this.updateInstallError = '';
    this.updateInstallNotice = '';
    this.cdr.markForCheck();
    const triedVersion = this.updateAvailableVersion;
    try {
      await installUpdateAndReconcile(this.tauri, {
        expectedVersion: triedVersion,
      });
    } catch (e: unknown) {
      await this.handleInstallFailure(e, triedVersion);
    }
    this.updateInstalling = false;
    this.cdr.markForCheck();
  }

  private async handleInstallFailure(e: unknown, triedVersion: string): Promise<void> {
    const newerVersion = await recheckNewerVersion(this.tauri, triedVersion);
    if (newerVersion) {
      this.updateAvailableVersion = newerVersion;
      this.updateInstallNotice = newerVersionNoticeText(newerVersion);
      return;
    }
    this.updateInstallError = e instanceof Error ? e.message : String(e);
  }
}

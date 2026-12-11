import {
  ChangeDetectionStrategy,
  ChangeDetectorRef,
  Component,
  OnDestroy,
  OnInit,
  computed,
  effect,
  inject,
  signal,
} from '@angular/core';
import { TauriService } from '../services/tauri.service';
import {
  cancelGithubOauth,
  cancelSharepointOauth,
  cancelSlackOauth,
  deleteIntegrationCredentials,
  getIntegrations,
  getSlackFeatures,
  openUrl,
  saveIntegrationCredentials,
  saveRedmineMappings,
  setIntegrationEnabled,
  setOsIntegrationEnabled,
  startGithubOauth,
  startSharepointOauth,
  startSlackOauth,
  validateOsIntegrationsOnStartup,
} from '../services/tauri-commands.generated';
import { ProjectStateService } from '../services/project-state.service';
import { LoggerService } from '../services/logger.service';
import { FeatureFlagsService } from '../services/feature-flags.service';
import {
  DeviceCodeInfo,
  LoopbackFlowStart,
  IntegrationsResponse,
  IntegrationStatusEntry,
  isGitForge,
  OAuthFlowStatus,
  OAuthProgressEvent,
  OsIntegrationStatusEntry,
  OsIntegrationValidation,
  SlackFeatureStatus,
} from '../models/integration';
import { ServiceCardComponent, SaveCredentialsEvent } from './service-card/service-card.component';
import { IntegrationAccessComponent } from '../shared/integration-access/integration-access.component';
import { RedmineConfigComponent } from './redmine-config/redmine-config.component';
import { GitRepositoriesComponent } from './git-repositories/git-repositories.component';
import { IdeBridgeComponent } from './ide-bridge/ide-bridge.component';
import { SlackMessageFooterComponent } from './slack-message-footer/slack-message-footer.component';
import { BrowserIntegrationComponent } from './browser-integration/browser-integration.component';
import { RecreateOnDirective } from '../shared/recreate-on.directive';
import { ProjectPillComponent } from '../project-switcher/project-pill.component';

/** Per-service dot colour cycle used in the table. */
const SERVICE_DOT_COLOURS: readonly string[] = [
  'var(--accent)',
  'var(--violet)',
  'var(--teal)',
  'var(--amber)',
  'var(--green)',
];

/**
 * Returns the deterministic dot colour for a service row (index into the palette, unless unconfigured/disabled).
 * @param svc - the integration status entry
 * @param index - the row index in the rendered list
 */
function dotColourFor(svc: IntegrationStatusEntry, index: number): string {
  if (!svc.configured && !svc.enabled) return 'var(--ink-mute)';
  return SERVICE_DOT_COLOURS[index % SERVICE_DOT_COLOURS.length];
}

/** Manages MCP service integrations and native OS integration toggles. */
@Component({
  selector: 'app-integrations',
  imports: [
    ServiceCardComponent,
    RedmineConfigComponent,
    GitRepositoriesComponent,
    IntegrationAccessComponent,
    IdeBridgeComponent,
    SlackMessageFooterComponent,
    BrowserIntegrationComponent,
    ProjectPillComponent,
    RecreateOnDirective,
  ],
  changeDetection: ChangeDetectionStrategy.OnPush,
  template: `
    <div
      class="flex h-11 flex-shrink-0 items-center gap-3 border-b border-[var(--line)] bg-[var(--bg-1)] px-4 md:px-6"
      data-testid="integrations-header"
    >
      <h1
        class="view-title view-title-page truncate text-[var(--ink)]"
        data-testid="integrations-title"
      >
        Service integrations
      </h1>
      <div class="ml-auto flex flex-shrink-0 items-center gap-3">
        <app-project-pill />
      </div>
    </div>

    <div class="flex-1 overflow-y-auto p-4 md:p-6" data-testid="integrations-body">
      <div class="mx-auto max-w-3xl">
        @if (error) {
          <div
            class="mb-4 rounded ring-1 ring-red-500/40 bg-red-500/[0.06] px-3 py-2 text-[12px] text-red-300 whitespace-pre-line"
            data-testid="integrations-error"
            role="alert"
          >
            {{ error }}
          </div>
        }

        @if (osIntegrationsAutoDisabled.length > 0) {
          <div
            class="mb-4 rounded ring-1 ring-amber-500/40 bg-amber-500/[0.06] px-3 py-2 text-[12px] text-amber-300 whitespace-pre-line"
            data-testid="integrations-os-auto-disabled"
            role="status"
          >
            <div class="font-medium mb-1">
              OS integration{{ osIntegrationsAutoDisabled.length > 1 ? 's' : '' }} disabled
            </div>
            <div class="mb-2">
              macOS does not currently grant Speedwave permission for the integration{{
                osIntegrationsAutoDisabled.length > 1 ? 's' : ''
              }}
              below. Click the toggle to re-enable — you'll see a fresh permission prompt.
            </div>
            @for (entry of osIntegrationsAutoDisabled; track entry.service) {
              <div class="mb-1">
                <span class="mono uppercase tracking-wider">{{ entry.service }}</span>:
                {{ entry.reason }}
              </div>
            }
            <button
              type="button"
              class="mt-1 underline opacity-80 hover:opacity-100"
              (click)="dismissOsIntegrationsAutoDisabled()"
              data-testid="integrations-os-auto-disabled-dismiss"
            >
              Dismiss
            </button>
          </div>
        }

        <h2
          class="view-title view-title-section mb-3 text-[var(--ink)]"
          data-testid="integrations-services-title"
        >
          Services
        </h2>

        <div
          class="overflow-hidden rounded border border-[var(--line)]"
          data-testid="integrations-table-wrapper"
        >
          <table class="w-full text-[13px]" data-testid="integrations-table">
            <caption class="sr-only">
              Available service integrations
            </caption>
            <thead
              class="mono border-b border-[var(--line)] bg-[var(--bg-1)] text-[10px] uppercase tracking-widest text-[var(--ink-mute)]"
            >
              <tr>
                <th class="px-4 py-2 text-left font-normal" scope="col">service</th>
                <th class="px-4 py-2 text-left font-normal" scope="col">status</th>
                <th class="hidden px-4 py-2 text-left font-normal md:table-cell" scope="col">
                  ver
                </th>
                <th class="hidden px-4 py-2 text-left font-normal lg:table-cell" scope="col">
                  latency
                </th>
                <th class="hidden px-4 py-2 text-left font-normal lg:table-cell" scope="col">
                  mount
                </th>
                <th class="px-4 py-2 text-right font-normal" scope="col">on</th>
              </tr>
            </thead>
            <tbody class="divide-y divide-[var(--line)]">
              @for (svc of services; track svc.service; let idx = $index) {
                <tr
                  class="hover-bg cursor-pointer"
                  [attr.data-testid]="'integrations-row-' + svc.service"
                  (click)="toggleExpand(svc.service)"
                  (keydown.enter)="toggleExpand(svc.service)"
                  tabindex="0"
                  role="button"
                  [attr.aria-expanded]="expandedService === svc.service"
                >
                  <td class="px-4 py-2.5">
                    <div class="flex items-center gap-2">
                      <span
                        [style.color]="dotColour(svc, idx)"
                        [attr.data-testid]="'integrations-dot-' + svc.service"
                      >
                        {{ svc.configured ? '●' : '○' }}
                      </span>
                      <span
                        [style.color]="svc.configured ? 'var(--ink)' : 'var(--ink-dim)'"
                        data-testid="integrations-row-name"
                      >
                        {{ svc.service }}
                      </span>
                    </div>
                  </td>
                  <td class="px-4 py-2.5">
                    @switch (statusOf(svc)) {
                      @case ('running') {
                        <span class="pill green" data-testid="integrations-row-status"
                          >running</span
                        >
                      }
                      @case ('starting') {
                        <span class="pill amber" data-testid="integrations-row-status"
                          >starting</span
                        >
                      }
                      @case ('disabled') {
                        <span class="pill" data-testid="integrations-row-status">disabled</span>
                      }
                      @default {
                        <button
                          type="button"
                          class="pill accent hover:bg-[var(--accent-soft)]"
                          data-testid="integrations-row-configure"
                          (click)="toggleExpand(svc.service); $event.stopPropagation()"
                        >
                          configure →
                        </button>
                      }
                    }
                  </td>
                  <td
                    class="mono hidden px-4 py-2.5 text-[var(--ink-mute)] md:table-cell"
                    data-testid="integrations-row-ver"
                  >
                    {{ versionFor(svc) }}
                  </td>
                  <td
                    class="mono hidden px-4 py-2.5 text-[var(--ink-dim)] lg:table-cell"
                    data-testid="integrations-row-latency"
                  >
                    {{ svc.enabled && svc.configured ? '—' : '—' }}
                  </td>
                  <td
                    class="mono hidden px-4 py-2.5 lg:table-cell"
                    [style.color]="mountFor(svc) === ':rw' ? 'var(--accent)' : 'var(--ink-mute)'"
                    data-testid="integrations-row-mount"
                  >
                    {{ mountFor(svc) }}
                  </td>
                  <td class="px-4 py-2.5 text-right">
                    <button
                      type="button"
                      class="toggle ml-auto"
                      [class.on]="svc.enabled"
                      [attr.aria-pressed]="svc.enabled"
                      [attr.aria-label]="(svc.enabled ? 'Disable ' : 'Enable ') + svc.service"
                      [attr.data-testid]="'integrations-row-toggle-' + svc.service"
                      (click)="onRowToggle(svc, $event)"
                    ></button>
                  </td>
                </tr>
              }
            </tbody>
          </table>
        </div>

        @if (expandedService) {
          @for (svc of services; track svc.service) {
            @if (svc.service === expandedService) {
              <div
                class="mt-6 overflow-hidden rounded ring-1 ring-[var(--accent-dim)]"
                [attr.data-testid]="'integrations-expanded-' + svc.service"
              >
                @if (svc.service === 'redmine') {
                  <app-redmine-config
                    [svc]="svc"
                    [expanded]="true"
                    (toggleExpand)="toggleExpand($event)"
                    (toggleService)="handleToggleService($event)"
                    (saveCredentials)="handleSaveCredentials($event)"
                    (deleteCredentials)="deleteCredentials($event)"
                  />
                } @else {
                  @if (svc.oauth_action_required === 'scope_mismatch') {
                    <div
                      class="m-3 rounded border border-amber-500/40 bg-amber-500/10 p-3 text-sm"
                      data-testid="integrations-oauth-reauth-banner"
                    >
                      <p class="text-[var(--ink)]">
                        {{ svc.display_name }} authorisation is incomplete or expired. Sign in again
                        to restore access.
                      </p>
                      <button
                        type="button"
                        class="pill accent mt-2 hover:bg-[var(--accent-soft)]"
                        data-testid="integrations-oauth-reauth-button"
                        (click)="handleStartOAuth({ svc: svc, credentials: svc.current_values })"
                      >
                        Re-authorise {{ svc.display_name }}
                      </button>
                    </div>
                  }
                  <app-service-card
                    [svc]="svc"
                    [project]="activeProject"
                    [expanded]="true"
                    [oauthStatus]="oauthService === svc.service ? oauthStatus : null"
                    [deviceCodeInfo]="oauthService === svc.service ? deviceCodeInfo : null"
                    [oauthStatusMessage]="oauthService === svc.service ? oauthStatusMessage : ''"
                    [redirectUri]="oauthService === svc.service ? oauthRedirectUri : null"
                    (toggleExpand)="toggleExpand($event)"
                    (toggleService)="handleToggleService($event)"
                    (saveCredentials)="handleSaveCredentials($event)"
                    (deleteCredentials)="deleteCredentials($event)"
                    (startOAuth)="handleStartOAuth($event)"
                    (cancelOAuth)="handleCancelOAuth()"
                    (openVerificationUrl)="handleOpenVerificationUrl($event)"
                  />
                  @if (activeProject && isGitForge(svc.service)) {
                    <app-git-repositories
                      [project]="activeProject"
                      [service]="svc.service"
                      [enabled]="svc.enabled"
                    />
                  }
                  @if (svc.service === 'slack' && slackFeatures().length > 0) {
                    <div
                      class="m-3 rounded border border-[var(--line)] p-3 text-sm"
                      data-testid="integrations-slack-features"
                    >
                      <p
                        class="mono mb-2 text-[10px] uppercase tracking-widest text-[var(--ink-mute)]"
                      >
                        Features
                      </p>
                      @for (feature of slackFeatures(); track feature.id) {
                        <div
                          class="flex items-center gap-3 py-1"
                          [attr.data-testid]="'integrations-slack-feature-' + feature.id"
                        >
                          <span class="text-[var(--ink)]">{{ feature.label }}</span>
                          @if (feature.enabled) {
                            <span
                              class="pill green ml-auto"
                              [attr.data-testid]="
                                'integrations-slack-feature-enabled-' + feature.id
                              "
                              >enabled</span
                            >
                          } @else {
                            <button
                              type="button"
                              class="pill accent ml-auto hover:bg-[var(--accent-soft)]"
                              [disabled]="oauthFlowRunning()"
                              [attr.data-testid]="'integrations-slack-feature-enable-' + feature.id"
                              (click)="handleEnableSlackFeature(svc, feature.id)"
                            >
                              Enable
                            </button>
                          }
                        </div>
                      }
                      @if (slackFeatureError()) {
                        <p
                          class="mt-2 text-[12px] text-red-300"
                          role="alert"
                          data-testid="integrations-slack-feature-error"
                        >
                          {{ slackFeatureError() }}
                        </p>
                      }
                    </div>
                  }
                }
                @if (svc.service === 'slack' && svc.configured && activeProject) {
                  <app-slack-message-footer [project]="activeProject" />
                }
                @if (activeProject) {
                  <div class="px-5 py-3">
                    <app-integration-access
                      [project]="activeProject"
                      [service]="svc.service"
                      [displayName]="svc.display_name"
                    />
                  </div>
                }
              </div>
            }
          }
        }

        <div class="mt-6" data-testid="integrations-ide-bridge-slot">
          <app-ide-bridge />
        </div>

        @if (browserFlag()) {
          <div class="mt-6" data-testid="integrations-browser-slot">
            <app-browser-integration *appRecreateOn="activeProject" [project]="activeProject" />
          </div>
        }

        @if (osIntegrations.length > 0) {
          <section class="mt-6" data-testid="integrations-os">
            <h2
              class="view-title view-title-section mb-3 text-[var(--ink)]"
              data-testid="integrations-os-title"
            >
              OS Integrations
            </h2>
            <div class="overflow-hidden rounded border border-[var(--line)]">
              <div class="divide-y divide-[var(--line)]">
                @for (os of osIntegrations; track os.service) {
                  <div [attr.data-testid]="'integrations-os-row-' + os.service">
                    <div class="flex items-center gap-3 px-4 py-2.5">
                      <span class="mono text-[13px] text-[var(--ink)]">{{ os.display_name }}</span>
                      <span class="mono text-[11px] text-[var(--ink-mute)]">{{
                        os.description
                      }}</span>
                      <button
                        type="button"
                        class="toggle ml-auto"
                        [class.on]="os.enabled"
                        [attr.aria-pressed]="os.enabled"
                        [attr.aria-label]="(os.enabled ? 'Disable ' : 'Enable ') + os.service"
                        [attr.data-testid]="'integrations-os-toggle-' + os.service"
                        (click)="onOsToggleClick(os, $event)"
                      ></button>
                    </div>
                    @if (os.enabled && activeProject) {
                      <div class="border-t border-[var(--line)] bg-[var(--bg-1)] px-4 py-3">
                        <app-integration-access
                          [project]="activeProject"
                          [service]="os.service"
                          [displayName]="os.display_name"
                        />
                      </div>
                    }
                  </div>
                }
              </div>
            </div>
          </section>
        }
      </div>
    </div>
  `,
  host: {
    class: 'flex h-full flex-1 flex-col overflow-hidden bg-[var(--bg)] text-[var(--ink)]',
  },
})
export class IntegrationsComponent implements OnInit, OnDestroy {
  /** List of container-based MCP service integrations. */
  services: IntegrationStatusEntry[] = [];
  /** List of native OS integrations (reminders, calendar, mail, notes). */
  osIntegrations: OsIntegrationStatusEntry[] = [];
  /** Currently expanded service card, or null if none. */
  expandedService: string | null = null;
  /** Error message to display, empty if none. */
  error = '';
  /** Name of the currently active project. */
  activeProject: string | null = null;
  /** OS integrations auto-disabled at startup because macOS TCC denies their prior permission. */
  osIntegrationsAutoDisabled: OsIntegrationValidation[] = [];
  /** In-flight or completed validation promises keyed by project. */
  private static validationByProject = new Map<string, Promise<void>>();

  /** Opt-in Slack features of the signed-in grant; empty while Slack is not signed in. */
  readonly slackFeatures = signal<SlackFeatureStatus[]>([]);
  /** Readable reason the last feature enable did not complete, empty if none. */
  readonly slackFeatureError = signal('');
  private slackEnablingFeature: string | null = null;

  /** OAuth state */
  oauthStatus: OAuthFlowStatus | null = null;
  deviceCodeInfo: DeviceCodeInfo | null = null;
  /** Redirect URI shown while a loopback flow awaits the browser callback. */
  oauthRedirectUri: string | null = null;
  oauthStatusMessage = '';
  activeOAuthRequestId: string | null = null;
  /** Which service the currently-running OAuth flow belongs to (`sharepoint` | `github`). */
  oauthService: string | null = null;
  private oauthProjectAtStart: string | null = null;
  private oauthStartNonce = 0;
  private unlistenOAuth: (() => void) | null = null;
  private unlistenGithubOAuth: (() => void) | null = null;
  private unlistenSlackOAuth: (() => void) | null = null;

  private cdr = inject(ChangeDetectorRef);
  private tauri = inject(TauriService);
  private projectState = inject(ProjectStateService);
  private logger = inject(LoggerService);
  private flags = inject(FeatureFlagsService);
  private unsubProjectSettled: (() => void) | null = null;
  private unsubStatusRefresher: (() => void) | null = null;

  protected readonly isGitForge = isGitForge;
  protected readonly browserFlag = computed(() => this.flags.enabled('browser'));

  /** Reloads the list when the Office flag changes. */
  constructor() {
    effect(() => {
      this.flags.enabled('office');
      if (this.activeProject) void this.loadIntegrations();
    });
  }

  /** Loads the active project and integrations on init. */
  async ngOnInit(): Promise<void> {
    await this.loadActiveProject();
    await this.loadIntegrations();
    this.runInitialOsValidation();
    this.unsubProjectSettled = this.projectState.onProjectSettled(async () => {
      if (this.activeOAuthRequestId || this.oauthStatus === 'starting') {
        await this.handleCancelOAuth();
        this.slackFeatureError.set('');
      }
      await this.loadActiveProject();
      await this.loadIntegrations();
    });
    this.unsubStatusRefresher = this.projectState.registerIntegrationStatusRefresher(() => {
      void this.loadIntegrations();
    });

    this.unlistenOAuth = await this.subscribeOAuthProgress(
      'sharepoint_oauth_progress',
      'sharepoint'
    );
    this.unlistenGithubOAuth = await this.subscribeOAuthProgress('github_oauth_progress', 'github');
    this.unlistenSlackOAuth = await this.subscribeOAuthProgress('slack_oauth_progress', 'slack');
  }

  /**
   * Subscribe to an OAuth-progress event channel emitted by the Tauri side.
   * @param eventName - the Tauri event channel to listen on
   * @param service - the integration the events belong to
   */
  private subscribeOAuthProgress(
    eventName: 'sharepoint_oauth_progress' | 'github_oauth_progress' | 'slack_oauth_progress',
    service: 'sharepoint' | 'github' | 'slack'
  ): Promise<() => void> {
    return this.tauri
      .listen<OAuthProgressEvent>(eventName, async (event) => {
        try {
          const payload = (event as { payload: OAuthProgressEvent }).payload;
          if (payload.request_id !== this.activeOAuthRequestId) return;

          this.oauthStatus = payload.status;
          this.oauthStatusMessage = payload.message;
          if (service === 'slack') {
            this.settleSlackFlow(payload);
          }
          if (payload.status === 'awaiting_redirect') {
            this.oauthRedirectUri = payload.message;
          }
          if (payload.status === 'success') {
            const flowProject = this.oauthProjectAtStart;
            const enabledFeature = service === 'slack' ? this.slackEnablingFeature : null;
            if (service === 'slack') {
              this.slackEnablingFeature = null;
              this.slackFeatureError.set('');
            }
            this.deviceCodeInfo = null;
            this.oauthRedirectUri = null;
            this.activeOAuthRequestId = null;
            this.oauthProjectAtStart = null;
            this.oauthService = null;
            if (flowProject !== this.activeProject) return;
            await this.loadIntegrations();
            if (flowProject !== this.activeProject) return;
            if (enabledFeature) this.reportFeatureNotGranted(enabledFeature);
            await this.autoEnableIfConfigured(service);
            this.projectState.requestRestart();
          }
          if (['error', 'expired', 'cancelled'].includes(payload.status)) {
            this.deviceCodeInfo = null;
            this.oauthRedirectUri = null;
            this.activeOAuthRequestId = null;
            this.oauthService = null;
          }
        } catch (e: unknown) {
          this.error = e instanceof Error ? e.message : String(e);
        }
        this.cdr.markForCheck();
      })
      .catch((e: unknown) => {
        this.logger.warn(`${eventName} listener registration failed: ${String(e)}`);
        return () => {};
      });
  }

  /** Cleans up event listeners. */
  ngOnDestroy(): void {
    if (this.unsubProjectSettled) {
      this.unsubProjectSettled();
      this.unsubProjectSettled = null;
    }
    if (this.unsubStatusRefresher) {
      this.unsubStatusRefresher();
      this.unsubStatusRefresher = null;
    }
    if (this.unlistenOAuth) {
      this.unlistenOAuth();
      this.unlistenOAuth = null;
    }
    if (this.unlistenGithubOAuth) {
      this.unlistenGithubOAuth();
      this.unlistenGithubOAuth = null;
    }
    if (this.unlistenSlackOAuth) {
      this.unlistenSlackOAuth();
      this.unlistenSlackOAuth = null;
    }
  }

  /** Syncs the active project from ProjectStateService. */
  loadActiveProject(): void {
    this.activeProject = this.projectState.activeProject();
    this.cdr.markForCheck();
  }

  /**
   * Runs OS validation once per project per session (cached as a static promise); re-entering the view does not re-spawn 4 CLIs.
   * A stale entry persists for the app session — a mid-session permission change won't refresh the banner until next launch (accepted trade-off).
   */
  runInitialOsValidation(): Promise<void> {
    if (!this.activeProject) return Promise.resolve();
    const project = this.activeProject;
    const cached = IntegrationsComponent.validationByProject.get(project);
    if (cached) return cached;
    const inflight = this.validateOsIntegrations().then(async () => {
      if (this.activeProject === project && this.osIntegrationsAutoDisabled.length > 0) {
        await this.loadIntegrations();
      }
    });
    IntegrationsComponent.validationByProject.set(project, inflight);
    return inflight;
  }

  /** Spawns 4 native CLIs to verify every enabled OS integration still has macOS TCC permission; auto-disables those that don't and populates `osIntegrationsAutoDisabled`. */
  async validateOsIntegrations(): Promise<void> {
    if (!this.activeProject) {
      this.logger.debug('[integrations] validateOsIntegrations skipped — no active project');
      return;
    }
    this.logger.info(`[integrations] validateOsIntegrations start project=${this.activeProject}`);
    try {
      const result = await validateOsIntegrationsOnStartup<OsIntegrationValidation[]>(this.tauri, {
        project: this.activeProject,
      });
      this.osIntegrationsAutoDisabled = Array.isArray(result) ? result : [];
      if (this.osIntegrationsAutoDisabled.length === 0) {
        this.logger.info('[integrations] validateOsIntegrations done — no auto-disabled services');
      } else {
        for (const entry of this.osIntegrationsAutoDisabled) {
          this.logger.warn(
            `[integrations] auto-disabled os.${entry.service} (was enabled, TCC denied) — reason: ${entry.reason}`
          );
        }
        this.logger.info(
          `[integrations] validateOsIntegrations done — auto-disabled ${this.osIntegrationsAutoDisabled.length} service(s): ${this.osIntegrationsAutoDisabled.map((v) => v.service).join(',')}`
        );
      }
    } catch (e: unknown) {
      const msg = e instanceof Error ? e.message : String(e);
      this.logger.error(`[integrations] validateOsIntegrations failed (non-fatal): ${msg}`);
      this.osIntegrationsAutoDisabled = [];
    }
    this.cdr.markForCheck();
  }

  /** Dismisses the auto-disabled banner. Call after the user reads it. */
  dismissOsIntegrationsAutoDisabled(): void {
    this.osIntegrationsAutoDisabled = [];
    this.cdr.markForCheck();
  }

  /** Fetches integration status entries from the backend. */
  async loadIntegrations(): Promise<void> {
    if (!this.activeProject) return;
    try {
      const response = await getIntegrations<IntegrationsResponse>(this.tauri, {
        project: this.activeProject,
      });
      const officeOn = this.flags.enabled('office');
      this.services = response.services.filter((s) => officeOn || s.service !== 'office');
      this.osIntegrations = response.os;
      await this.loadSlackFeatures();
    } catch (e: unknown) {
      this.error = e instanceof Error ? e.message : String(e);
    }
    this.cdr.markForCheck();
  }

  /** Refreshes the Slack card's feature list from the stored grant. */
  private async loadSlackFeatures(): Promise<void> {
    const slack = this.services.find((s) => s.service === 'slack');
    if (!slack?.configured) {
      this.slackFeatures.set([]);
      return;
    }
    const features = await getSlackFeatures<SlackFeatureStatus[]>(this.tauri, {
      project: this.activeProject,
    });
    this.slackFeatures.set(features ?? []);
  }

  /**
   * Starts the Slack sign-in that adds one feature's scopes to the current grant.
   * @param svc - the Slack integration entry
   * @param featureId - the feature to enable
   */
  async handleEnableSlackFeature(svc: IntegrationStatusEntry, featureId: string): Promise<void> {
    if (this.oauthFlowRunning()) return;
    this.slackFeatureError.set('');
    this.slackEnablingFeature = featureId;
    await this.handleStartOAuth({ svc, credentials: {}, enableFeature: featureId });
    if (!this.oauthFlowRunning()) this.slackEnablingFeature = null;
  }

  /** True while an OAuth flow is starting or waiting for the browser. */
  oauthFlowRunning(): boolean {
    return this.oauthStatus === 'starting' || this.oauthStatus === 'polling';
  }

  /**
   * Shows a readable reason inline when a Slack sign-in fails or an enable is cancelled; success is settled after the integration list reloads.
   * @param payload - the Slack OAuth progress event
   */
  private settleSlackFlow(payload: OAuthProgressEvent): void {
    const enabling = this.slackEnablingFeature;
    if (payload.status === 'error') {
      this.slackFeatureError.set(payload.message);
      this.slackEnablingFeature = null;
    } else if (payload.status === 'cancelled' || payload.status === 'expired') {
      if (enabling) this.reportFeatureEnableCancelled(enabling);
      this.slackEnablingFeature = null;
    }
  }

  /**
   * Names the feature in the inline message for an enable the user abandoned.
   * @param featureId - the feature whose enable did not finish
   */
  private reportFeatureEnableCancelled(featureId: string): void {
    this.slackFeatureError.set(
      `Enabling ${this.slackFeatureLabel(featureId)} was cancelled. The rest of the Slack integration keeps working.`
    );
  }

  /**
   * Names the feature in the inline message when a sign-in succeeded but the refreshed grant still lacks it.
   * @param featureId - the feature the sign-in was meant to enable
   */
  private reportFeatureNotGranted(featureId: string): void {
    const feature = this.slackFeatures().find((f) => f.id === featureId);
    if (feature && !feature.enabled) {
      this.slackFeatureError.set(
        `Slack signed in but did not grant ${feature.label.toLowerCase()}. The rest of the Slack integration keeps working.`
      );
    }
  }

  private slackFeatureLabel(featureId: string): string {
    return (
      this.slackFeatures()
        .find((f) => f.id === featureId)
        ?.label.toLowerCase() ?? 'this feature'
    );
  }

  /**
   * Expands or collapses the credential form for a service card.
   * @param service - the service identifier to toggle
   */
  toggleExpand(service: string): void {
    this.expandedService = this.expandedService === service ? null : service;
    this.cdr.markForCheck();
  }

  /**
   * Returns the table dot colour for a service row.
   * @param svc - the integration status entry
   * @param idx - the row index in the rendered list
   */
  dotColour(svc: IntegrationStatusEntry, idx: number): string {
    return dotColourFor(svc, idx);
  }

  /**
   * Returns the status pill semantic for a row.
   * @param svc Integration status entry to classify.
   */
  statusOf(svc: IntegrationStatusEntry): 'running' | 'starting' | 'disabled' | 'configure' {
    if (!svc.configured) return 'configure';
    if (!svc.enabled) return 'disabled';
    return 'running';
  }

  /**
   * Placeholder version label until the runtime exposes one — keeps layout stable.
   * @param svc Integration status entry whose version label is requested.
   */
  versionFor(svc: IntegrationStatusEntry): string {
    return svc.configured ? 'configured' : '—';
  }

  /**
   * Every built-in worker mounts /tokens read-only (ADR-060: OAuth refresh
   * runs on the host, so no worker needs :rw).
   * @param svc - the integration status entry
   */
  mountFor(svc: IntegrationStatusEntry): string {
    if (!svc.configured) return '—';
    return ':ro';
  }

  /**
   * Handles a click on a row toggle — flips the enabled flag without expanding.
   * @param svc - the integration to toggle
   * @param event - the click event (used to stop propagation)
   */
  async onRowToggle(svc: IntegrationStatusEntry, event: Event): Promise<void> {
    event.stopPropagation();
    const previous = svc.enabled;
    const next = !previous;
    svc.enabled = next;
    this.cdr.markForCheck();
    try {
      await this.applyServiceToggle(svc, next);
    } catch (e: unknown) {
      svc.enabled = previous;
      this.error = e instanceof Error ? e.message : String(e);
    }
    this.cdr.markForCheck();
  }

  /**
   * Handles the toggleService event from a service card.
   * @param payload - the service and checkbox event to process
   * @param payload.svc - the integration to toggle
   * @param payload.event - the checkbox change event
   */
  async handleToggleService(payload: { svc: IntegrationStatusEntry; event: Event }): Promise<void> {
    await this.toggleService(payload.svc, payload.event);
  }

  /**
   * Handles the saveCredentials event from a service card.
   * @param payload - the service, credentials, and optional mappings to save
   */
  async handleSaveCredentials(payload: SaveCredentialsEvent): Promise<void> {
    this.error = '';
    try {
      await saveIntegrationCredentials(this.tauri, {
        project: this.activeProject,
        service: payload.svc.service,
        credentials: payload.credentials,
      });

      if (payload.mappings) {
        const mappings: Record<string, unknown> = {};
        for (const [k, v] of Object.entries(payload.mappings)) {
          mappings[k] = v;
        }
        await saveRedmineMappings(this.tauri, {
          project: this.activeProject,
          mappings,
        });
      }

      await this.loadIntegrations();
      await this.autoEnableIfConfigured(payload.svc.service);
      this.projectState.requestRestart();
    } catch (e: unknown) {
      this.error = e instanceof Error ? e.message : String(e);
    }
    this.cdr.markForCheck();
  }

  /**
   * Auto-enables a service if it became configured but is not yet enabled; shared by handleSaveCredentials and the OAuth success handler.
   * @param service - the integration to check and possibly enable
   */
  private async autoEnableIfConfigured(service: string): Promise<void> {
    const updated = this.services.find((s) => s.service === service);
    if (updated && updated.configured && !updated.enabled) {
      await setIntegrationEnabled(this.tauri, {
        project: this.activeProject,
        service,
        enabled: true,
      });
      updated.enabled = true;
      this.cdr.markForCheck();
    }
  }

  /**
   * Handles the startOAuth event from a service card.
   * @param payload - the service and non-oauth credentials
   * @param payload.svc - the integration to start OAuth for
   * @param payload.credentials - non-oauth field values from the form
   * @param payload.enableFeature - Slack feature whose scopes this sign-in adds
   */
  async handleStartOAuth(payload: {
    svc: IntegrationStatusEntry;
    credentials: Record<string, string>;
    enableFeature?: string;
  }): Promise<void> {
    if (this.oauthFlowRunning()) return;

    const myNonce = ++this.oauthStartNonce;
    this.oauthProjectAtStart = this.activeProject;
    this.oauthStatus = 'starting';
    this.oauthStatusMessage = '';
    this.error = '';
    this.cdr.markForCheck();

    const nonOAuthCreds = { ...payload.credentials };
    if (Object.keys(nonOAuthCreds).length > 0) {
      try {
        await saveIntegrationCredentials(this.tauri, {
          project: this.activeProject,
          service: payload.svc.service,
          credentials: nonOAuthCreds,
        });
      } catch (e: unknown) {
        if (myNonce !== this.oauthStartNonce) return;
        this.oauthStatus = null;
        this.error = e instanceof Error ? e.message : String(e);
        this.cdr.markForCheck();
        return;
      }
    }

    try {
      const result = await this.invokeOAuthStart(
        payload.svc.service,
        payload.credentials,
        payload.enableFeature
      );
      if (myNonce !== this.oauthStartNonce) return;
      this.deviceCodeInfo = 'user_code' in result ? result : null;
      this.activeOAuthRequestId = result.request_id;
      this.oauthService = payload.svc.service;
      this.oauthStatus = 'polling';
    } catch (e: unknown) {
      if (myNonce !== this.oauthStartNonce) return;
      this.oauthStatus = null;
      this.error = e instanceof Error ? e.message : String(e);
    }
    this.cdr.markForCheck();
  }

  /**
   * Per-service dispatcher for the `start_*_oauth` Tauri commands.
   * @param service - the integration to start OAuth for
   * @param credentials - non-oauth field values from the form
   * @param enableFeature - Slack feature whose scopes this sign-in adds
   */
  private invokeOAuthStart(
    service: string,
    credentials: Record<string, string>,
    enableFeature?: string
  ): Promise<DeviceCodeInfo | LoopbackFlowStart> {
    if (service === 'github') {
      return startGithubOauth<DeviceCodeInfo>(this.tauri, {
        project: this.activeProject,
      });
    }
    if (service === 'slack') {
      return startSlackOauth<LoopbackFlowStart>(this.tauri, {
        project: this.activeProject,
        ...(enableFeature ? { enableFeature } : {}),
      });
    }
    const clientId = credentials['client_id'] ?? '';
    const tenantId = credentials['tenant_id'] ?? '';
    if (!clientId || !tenantId) {
      return Promise.reject(new Error('Client ID and Tenant ID are required to start OAuth'));
    }
    return startSharepointOauth<DeviceCodeInfo>(this.tauri, {
      project: this.activeProject,
      clientId,
      tenantId,
    });
  }

  /** Cancels any active or starting OAuth flow. */
  async handleCancelOAuth(): Promise<void> {
    ++this.oauthStartNonce;
    const cancel =
      this.oauthService === 'github'
        ? cancelGithubOauth
        : this.oauthService === 'slack'
          ? cancelSlackOauth
          : cancelSharepointOauth;
    try {
      await cancel(this.tauri);
    } catch {}
    this.oauthService = null;
    this.activeOAuthRequestId = null;
    this.oauthProjectAtStart = null;
    this.deviceCodeInfo = null;
    this.oauthStatus = null;
    this.oauthStatusMessage = '';
    if (this.slackEnablingFeature) this.reportFeatureEnableCancelled(this.slackEnablingFeature);
    this.slackEnablingFeature = null;
    this.cdr.markForCheck();
  }

  /**
   * Opens the verification URL in the default browser.
   * @param url - the Microsoft verification URL
   */
  async handleOpenVerificationUrl(url: string): Promise<void> {
    try {
      await openUrl(this.tauri, { url });
    } catch {}
  }

  /**
   * Toggles a container-based service on or off.
   * @param svc - the integration to toggle
   * @param event - the checkbox change event
   */
  async toggleService(svc: IntegrationStatusEntry, event: Event): Promise<void> {
    const enabled = (event.target as HTMLInputElement).checked;
    try {
      await this.applyServiceToggle(svc, enabled);
    } catch (e: unknown) {
      this.error = e instanceof Error ? e.message : String(e);
      (event.target as HTMLInputElement).checked = !enabled;
    }
    this.cdr.markForCheck();
  }

  /**
   * SSOT for user-toggled MCP service. Persists enabled state and requests restart.
   * @param svc - the integration being toggled
   * @param enabled - target enabled state
   */
  private async applyServiceToggle(svc: IntegrationStatusEntry, enabled: boolean): Promise<void> {
    await setIntegrationEnabled(this.tauri, {
      project: this.activeProject,
      service: svc.service,
      enabled,
    });
    svc.enabled = enabled;
    if (enabled) {
      this.projectState.pendingJustEnabled = svc.service;
    }
    this.projectState.requestRestart();
  }

  /**
   * Click handler for OS integration toggle pill — flips state and persists.
   * @param os - the OS integration to toggle
   * @param event - the click event
   */
  async onOsToggleClick(os: OsIntegrationStatusEntry, event: Event): Promise<void> {
    event.stopPropagation();
    const previous = os.enabled;
    const next = !previous;
    os.enabled = next;
    this.cdr.markForCheck();
    this.logger.info(
      `[integrations] os toggle clicked service=${os.service} previous=${previous} next=${next}`
    );
    try {
      await setOsIntegrationEnabled(this.tauri, {
        project: this.activeProject,
        service: os.service,
        enabled: next,
      });
      this.logger.info(`[integrations] os toggle persisted service=${os.service} enabled=${next}`);
      if (this.osIntegrationsAutoDisabled.some((e) => e.service === os.service)) {
        this.osIntegrationsAutoDisabled = this.osIntegrationsAutoDisabled.filter(
          (e) => e.service !== os.service
        );
      }
      this.projectState.requestRestart();
    } catch (e: unknown) {
      os.enabled = previous;
      const msg = e instanceof Error ? e.message : String(e);
      this.logger.warn(
        `[integrations] os toggle failed service=${os.service} target=${next} reverted=${previous} reason=${msg}`
      );
      this.error = msg;
    }
    this.cdr.markForCheck();
  }

  /**
   * Toggles a native OS integration on or off.
   * @param os - the OS integration to toggle
   * @param event - the checkbox change event
   */
  async toggleOsService(os: OsIntegrationStatusEntry, event: Event): Promise<void> {
    const enabled = (event.target as HTMLInputElement).checked;
    try {
      await setOsIntegrationEnabled(this.tauri, {
        project: this.activeProject,
        service: os.service,
        enabled,
      });
      os.enabled = enabled;
      this.projectState.requestRestart();
    } catch (e: unknown) {
      this.error = e instanceof Error ? e.message : String(e);
      (event.target as HTMLInputElement).checked = !enabled;
    }
    this.cdr.markForCheck();
  }

  /**
   * Removes all credential files for a service.
   * @param svc - the integration to delete credentials for
   */
  async deleteCredentials(svc: IntegrationStatusEntry): Promise<void> {
    this.error = '';
    try {
      await deleteIntegrationCredentials(this.tauri, {
        project: this.activeProject,
        service: svc.service,
      });
      this.projectState.requestRestart();

      const updated = this.services.find((s) => s.service === svc.service);
      if (updated) {
        updated.configured = false;
        if (updated.enabled) {
          await setIntegrationEnabled(this.tauri, {
            project: this.activeProject,
            service: svc.service,
            enabled: false,
          });
          updated.enabled = false;
        }
      }

      await this.loadIntegrations();
    } catch (e: unknown) {
      this.error = e instanceof Error ? e.message : String(e);
    }
    this.cdr.markForCheck();
  }
}

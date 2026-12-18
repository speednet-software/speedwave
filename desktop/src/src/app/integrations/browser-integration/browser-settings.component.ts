import {
  ChangeDetectionStrategy,
  Component,
  effect,
  inject,
  input,
  signal,
  untracked,
} from '@angular/core';
import { Router } from '@angular/router';

import { TauriService } from '../../services/tauri.service';
import { browserSettings, setBrowserSettings } from '../../services/tauri-commands.generated';
import {
  BrowserLevel,
  BrowserSettings,
  BrowserSettingsView,
  BrowserSiteRule,
  BrowserSitesMode,
} from '../../models/browser';
import { READ_ONLY_SECTION_ID } from '../../models/access';
import { SECURITY_SECTION_ID } from '../../models/security-policy';
import { BROWSER_SERVICE } from '../../models/integration';
import { errorText } from '../../shared/error-text';
import { ToggleComponent } from '../../shared/toggle.component';
import { IntegrationAccessComponent } from '../../shared/integration-access/integration-access.component';

const LEVEL_ORDER: readonly BrowserLevel[] = ['view', 'browse', 'act'];

const LEVEL_LABELS: Readonly<Record<BrowserLevel, string>> = {
  view: 'View only',
  browse: 'Browse',
  act: 'Browse and act',
};

const LEVELS: readonly { value: BrowserLevel; label: string; description: string }[] = [
  {
    value: 'view',
    label: LEVEL_LABELS.view,
    description: 'Reads the tabs you add. Does not load pages or send input.',
  },
  {
    value: 'browse',
    label: LEVEL_LABELS.browse,
    description:
      'Also opens pages, follows links and scrolls on the sites allowed for this project. Opening a page can change things on that site: it can mark a message as read, record a visit under your name, or use up a one-time link.',
  },
];

const SITES_MODES: readonly { value: BrowserSitesMode; label: string }[] = [
  { value: 'list', label: 'Only sites on the list' },
  { value: 'ask', label: 'Ask about new sites' },
];

const NOT_COVERED: readonly string[] = [
  'A page can contain text written to mislead the agent.',
  'What the agent reads becomes part of the conversation with the model. Other tools (web fetch, commands, other integrations) can send it elsewhere. No browser level blocks that.',
  'Password fields and saved passwords are hidden from the agent, and text that looks like a token or key is masked. Other text on the page is not.',
  "Speedwave's extension, not Chrome, keeps the agent inside the Speedwave tab group.",
  'A page can open new tabs or move to another site on its own. The agent stops reading a tab when it leaves the sites you allowed.',
  'Another extension, such as a password manager, can pause the agent on a page.',
];

/** Browser settings of one project. */
@Component({
  selector: 'app-browser-settings',
  imports: [ToggleComponent, IntegrationAccessComponent],
  changeDetection: ChangeDetectionStrategy.OnPush,
  host: { class: 'block' },
  template: `
    @let current = view();
    @if (current !== null) {
      <div class="space-y-4" data-testid="browser-settings">
        <fieldset data-testid="browser-level">
          <legend class="text-[12px] text-[var(--ink)]">
            What the agent can do in your browser
          </legend>
          @for (level of levels; track level.value) {
            <label class="mt-2 flex items-start gap-2">
              <input
                type="radio"
                name="browser-level"
                class="mt-1"
                [value]="level.value"
                [checked]="current.settings.level === level.value"
                [disabled]="busy() || aboveOrganization(level.value)"
                [attr.data-testid]="'browser-level-' + level.value"
                (change)="saveWith({ level: level.value })"
              />
              <span>
                <span
                  class="block text-[12px] text-[var(--ink)]"
                  [attr.data-testid]="'browser-level-' + level.value + '-label'"
                  >{{ level.label }}</span
                >
                <span class="block text-[11px] text-[var(--ink-mute)]">{{
                  level.description
                }}</span>
              </span>
            </label>
          }
          @if (levelsCapped()) {
            <p class="mt-2 text-[11px] text-[var(--ink-mute)]" data-testid="browser-level-org">
              Your organization allows at most {{ levelLabel(current.organization.max_level) }}.
            </p>
          }
          @if (current.read_only === 'organization') {
            <p class="mt-2 text-[11px] text-[var(--ink-mute)]" data-testid="browser-level-status">
              Currently view only, set by your organization.
            </p>
          } @else if (current.read_only !== null) {
            <p class="mt-2 text-[11px] text-[var(--ink-mute)]" data-testid="browser-level-status">
              Currently view only, from
              <a
                [href]="'/settings#' + settingsSection"
                (click)="openSettings($event, settingsSection)"
                class="text-inherit underline decoration-current/40 underline-offset-2 hover:decoration-current focus-visible:rounded-sm focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-current"
                data-testid="browser-level-settings-link"
                >read-only mode</a
              >.
            </p>
          }
        </fieldset>

        <details
          class="rounded border border-[var(--line)] p-3 text-[11.5px] leading-relaxed text-[var(--ink-dim)]"
          data-testid="browser-not-covered"
        >
          <summary class="cursor-pointer text-[12px] text-[var(--ink)]">
            What these levels do not cover
          </summary>
          <ul class="mt-1 list-disc space-y-1 pl-4">
            @for (item of notCovered; track item) {
              <li>{{ item }}</li>
            }
          </ul>
          <p class="mt-2" data-testid="browser-not-covered-closing">
            To reduce the risk: add only the sites the project needs, use a separate browser profile
            without your personal accounts, and keep other integrations read-only while the agent
            works with sensitive pages.
          </p>
        </details>

        <app-integration-access
          [project]="project()"
          [service]="browserService"
          displayName="Browser"
        />

        <fieldset data-testid="browser-sites">
          <legend class="text-[12px] text-[var(--ink)]">Sites:</legend>
          <div class="mt-1 flex flex-wrap gap-4">
            @for (mode of sitesModes; track mode.value) {
              <label class="flex items-center gap-2 text-[12px] text-[var(--ink)]">
                <input
                  type="radio"
                  name="browser-sites"
                  [value]="mode.value"
                  [checked]="current.settings.sites === mode.value"
                  [disabled]="busy()"
                  [attr.data-testid]="'browser-sites-' + mode.value"
                  (change)="saveWith({ sites: mode.value })"
                />
                {{ mode.label }}
              </label>
            }
          </div>
          @if (current.settings.sites === 'ask') {
            <p class="mt-1 text-[11px] text-[var(--ink-mute)]" data-testid="browser-sites-ask-help">
              You approve each new site when the agent first needs it. Read the site name before you
              approve.
            </p>
          }
        </fieldset>

        <div data-testid="browser-allowlist">
          @if (current.settings.allowlist.length > 0) {
            <ul class="mb-2">
              @for (rule of current.settings.allowlist; track rule.site) {
                <li
                  class="flex items-center gap-3 py-1"
                  [attr.data-testid]="'browser-site-row-' + rule.site"
                >
                  <span class="mono text-[12px] text-[var(--ink)]">{{ rule.site }}</span>
                  @let wildcard = isWildcard(rule);
                  <app-toggle
                    [testId]="'browser-site-build-urls-' + rule.site"
                    [ariaLabel]="'Let the agent build page addresses for ' + rule.site"
                    [checked]="rule.build_urls"
                    [disabled]="busy() || (wildcard && !rule.build_urls)"
                    (changed)="onBuildUrls(rule, $event)"
                  />
                  <span class="text-[11px] text-[var(--ink-mute)]">
                    <span class="text-[var(--ink)]">Agent can type addresses</span>
                    {{
                      wildcard
                        ? 'Only for an exact site address.'
                        : 'The agent can send any text to this site in the page address.'
                    }}
                  </span>
                  <button
                    type="button"
                    class="pill accent ml-auto hover:bg-[var(--accent-soft)]"
                    [disabled]="busy()"
                    [attr.aria-label]="'Remove ' + rule.site"
                    [attr.data-testid]="'browser-site-remove-' + rule.site"
                    (click)="removeSite(rule)"
                  >
                    Remove
                  </button>
                </li>
              }
            </ul>
          }
          <div class="flex items-center gap-2">
            <input
              type="text"
              class="mono min-w-0 flex-1 rounded border border-[var(--line)] bg-transparent px-2 py-1 text-[12px] text-[var(--ink)]"
              placeholder="https://example.com or *.example.com"
              aria-label="Site to allow"
              data-testid="browser-site-input"
              [value]="draft()"
              [disabled]="busy()"
              (input)="onDraft($event)"
              (keydown.enter)="addSite()"
            />
            <button
              type="button"
              class="pill accent hover:bg-[var(--accent-soft)]"
              data-testid="browser-site-add"
              [disabled]="busy() || draft().trim() === ''"
              (click)="addSite()"
            >
              Add
            </button>
          </div>
        </div>

        <div data-testid="browser-screenshot-row">
          <div class="flex items-center justify-between gap-3">
            <span class="text-[12px] text-[var(--ink)]"
              >Let the agent take screenshots of added tabs</span
            >
            <app-toggle
              testId="browser-screenshot"
              ariaLabel="Let the agent take screenshots of added tabs"
              [checked]="current.settings.screenshot"
              [disabled]="busy() || current.pii_policy_active"
              (changed)="onScreenshot($event)"
            />
          </div>
          @if (current.pii_policy_active) {
            <p class="mt-1 text-[11px] text-[var(--ink-mute)]" data-testid="browser-screenshot-pii">
              Screenshots are off while this project's PII policy is on. Change it in
              <a
                [href]="'/settings#' + securitySection"
                (click)="openSettings($event, securitySection)"
                class="text-inherit underline decoration-current/40 underline-offset-2 hover:decoration-current focus-visible:rounded-sm focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-current"
                data-testid="browser-screenshot-pii-link"
                >Security settings</a
              >.
            </p>
          }
        </div>
      </div>
    }
    @if (error()) {
      <p class="mt-2 text-[12px] text-red-300" role="alert" data-testid="browser-settings-error">
        {{ error() }}
      </p>
    }
  `,
})
export class BrowserSettingsComponent {
  readonly project = input<string | null>(null);

  protected readonly levels = LEVELS;
  protected readonly sitesModes = SITES_MODES;
  protected readonly notCovered = NOT_COVERED;
  protected readonly browserService = BROWSER_SERVICE;
  protected readonly settingsSection = READ_ONLY_SECTION_ID;
  protected readonly securitySection = SECURITY_SECTION_ID;
  protected readonly view = signal<BrowserSettingsView | null>(null);
  protected readonly busy = signal(false);
  protected readonly error = signal('');
  protected readonly draft = signal('');

  private readonly tauri = inject(TauriService);
  private readonly router = inject(Router);

  /** Reloads the settings when the project changes. */
  constructor() {
    effect(() => {
      const project = this.project();
      untracked(() => {
        this.view.set(null);
        this.error.set('');
        this.draft.set('');
        if (project) void this.load(project);
      });
    });
  }

  protected openSettings(event: Event, section: string): void {
    event.preventDefault();
    void this.router.navigate(['/settings'], { fragment: section });
  }

  protected aboveOrganization(level: BrowserLevel): boolean {
    const cap = this.view()?.organization.max_level ?? 'act';
    return LEVEL_ORDER.indexOf(level) > LEVEL_ORDER.indexOf(cap);
  }

  protected levelsCapped(): boolean {
    return this.levels.some((level) => this.aboveOrganization(level.value));
  }

  protected levelLabel(level: BrowserLevel): string {
    return LEVEL_LABELS[level];
  }

  protected isWildcard(rule: BrowserSiteRule): boolean {
    return rule.site.startsWith('*.');
  }

  protected onDraft(event: Event): void {
    this.draft.set((event.target as HTMLInputElement).value);
  }

  protected async addSite(): Promise<void> {
    const site = this.draft().trim();
    const current = this.view();
    if (!site || !current) return;
    const saved = await this.saveWith({
      allowlist: [
        ...current.settings.allowlist,
        { site, build_urls: !site.startsWith('*.'), trusted: false },
      ],
    });
    if (saved) this.draft.set('');
  }

  protected async removeSite(rule: BrowserSiteRule): Promise<void> {
    const current = this.view();
    if (!current) return;
    await this.saveWith({
      allowlist: current.settings.allowlist.filter((r) => r.site !== rule.site),
    });
  }

  protected async onBuildUrls(rule: BrowserSiteRule, event: Event): Promise<void> {
    const current = this.view();
    if (!current) return;
    const buildUrls = (event.target as HTMLInputElement).checked;
    if (buildUrls && this.isWildcard(rule)) return;
    await this.saveWith({
      allowlist: current.settings.allowlist.map((r) =>
        r.site === rule.site ? { ...r, build_urls: buildUrls } : r
      ),
    });
  }

  protected async onScreenshot(event: Event): Promise<void> {
    await this.saveWith({ screenshot: (event.target as HTMLInputElement).checked });
  }

  protected async saveWith(change: Partial<BrowserSettings>): Promise<boolean> {
    const project = this.project();
    const current = this.view();
    if (!project || !current) return false;
    this.busy.set(true);
    this.error.set('');
    try {
      const next = await setBrowserSettings<BrowserSettingsView>(this.tauri, {
        project,
        settings: { ...current.settings, ...change },
      });
      if (this.project() === project) this.view.set(next);
      return true;
    } catch (e: unknown) {
      this.error.set(errorText(e));
      this.view.set(null);
      await this.load(project);
      return false;
    } finally {
      this.busy.set(false);
    }
  }

  private async load(project: string): Promise<void> {
    try {
      const next = await browserSettings<BrowserSettingsView>(this.tauri, { project });
      if (this.project() === project && next) this.view.set(next);
    } catch (e: unknown) {
      this.error.set(errorText(e));
    }
  }
}

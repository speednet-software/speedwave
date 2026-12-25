import {
  ChangeDetectionStrategy,
  Component,
  DestroyRef,
  computed,
  effect,
  inject,
  input,
  signal,
  untracked,
} from '@angular/core';
import { NgTemplateOutlet } from '@angular/common';
import { Router } from '@angular/router';

import { TauriService } from '../../services/tauri.service';
import { BrowserScreenshotsRequestService } from '../../services/browser-screenshots-request.service';
import { browserSettings, setBrowserSettings } from '../../services/tauri-commands.generated';
import {
  BrowserConsentMode,
  BrowserLevel,
  BrowserReadOnlyCause,
  BrowserSettings,
  BrowserSettingsView,
  BrowserSiteRule,
  BrowserSitesMode,
  MAX_SITE_RULES,
} from '../../models/browser';
import { READ_ONLY_SECTION_ID } from '../../models/access';
import { SECURITY_SECTION_ID } from '../../models/security-policy';
import { BROWSER_SERVICE } from '../../models/integration';
import { errorText } from '../../shared/error-text';
import { IconComponent } from '../../shared/icon.component';
import { ToggleComponent } from '../../shared/toggle.component';
import { IntegrationAccessComponent } from '../../shared/integration-access/integration-access.component';

type LevelState = 'on' | 'saved' | 'not on yet';

type ScreensCondition = 'level' | 'screenshot';

/** Whether a browser is paired with Desktop, and whether one of them is connected now. */
export type BrowserLink = 'unpaired' | 'offline' | 'connected';

const SUMMARY_LEADS: Readonly<Record<BrowserLink, string>> = {
  unpaired: 'Agent access after pairing:',
  offline: 'Agent access when your browser connects:',
  connected: 'Agent access in this project:',
};

const LEVEL_ORDER: readonly BrowserLevel[] = ['view', 'browse', 'act'];

const LEVEL_LABELS: Readonly<Record<BrowserLevel, string>> = {
  view: 'View only',
  browse: 'Browse',
  act: 'Browse and act',
};

const LEVELS: readonly {
  value: BrowserLevel;
  label: string;
  description: string;
  caps: readonly string[];
}[] = [
  {
    value: 'view',
    label: LEVEL_LABELS.view,
    description: 'Reads the tabs you add to the session. Does not open pages or send input.',
    caps: ['reads added tabs', 'screenshots, if turned on'],
  },
  {
    value: 'browse',
    label: LEVEL_LABELS.browse,
    description:
      'Also opens pages, follows links and scrolls on the allowed sites. Opening a page can change things there: mark a message as read, record a visit, use up a one-time link.',
    caps: ['opens pages', 'follows links', 'scrolls'],
  },
  {
    value: 'act',
    label: LEVEL_LABELS.act,
    description:
      'Also clicks, types, chooses options and uploads project files on the allowed sites, signed in as you.',
    caps: ['clicks', 'types', 'submits forms', 'uploads files'],
  },
];

const READ_ONLY_REASONS: Readonly<Record<BrowserReadOnlyCause, string>> = {
  organization: 'set by your organization',
  project: 'for this project',
  integration: 'for this integration',
};

const SUMMARY_READ_ONLY: Readonly<Record<BrowserReadOnlyCause, string>> = {
  organization: 'read-only set by your organization',
  project: 'project read-only mode',
  integration: 'Always read-only',
};

const CONSENT_MODES: readonly { value: BrowserConsentMode; label: string; description: string }[] =
  [
    {
      value: 'careful',
      label: 'Careful · recommended',
      description:
        'Asks before it acts on a site, ordinary clicks included. You allow one action, or the site for 15 minutes in every conversation of this project. Deleting with a delete button asks every time, except on a site that works from screenshots, where a delete drawn in the picture is not recognised. Clearing text with keys counts as typing.',
    },
    {
      value: 'relaxed',
      label: 'Relaxed',
      description:
        'Asks only before typing, submitting, deleting and uploading, and before every action on a site that works from screenshots. Other clicks run without asking.',
    },
  ];

const SITES_MODES: readonly { value: BrowserSitesMode; label: string }[] = [
  { value: 'list', label: 'Only listed sites' },
  { value: 'ask', label: 'Ask about new sites' },
];

const FILTER_THRESHOLD = 8;

const SCROLL_THRESHOLD = 20;

const UNDO_MS = 6000;

const BUILD_URLS_WILDCARD_RULE = 'The agent can open any page only on an exact site address.';

const TRUSTED_WILDCARD_RULE = 'The agent can act without asking only on an exact site address.';

const TRUSTED_SCREENS_RULE =
  'The agent asks before every change on a site where it works from screenshots.';

const OTHER_SITE = 'other';

const SCREENS_FACTS: readonly { term: string; text: string }[] = [
  {
    term: 'Why it is riskier',
    text: 'Tokens and keys in the picture are not masked as they are in page text, and its text carries no mark that it comes from the page. Speedwave cannot tell what a button drawn in the picture does, so it does not recognise deleting, sending or paying there.',
  },
  {
    term: 'Why Browse and act alone is better',
    text: 'The agent uses named buttons and fields, so Speedwave can ask you before it deletes or sends, and leave payments and passwords to you. It also works with a PII policy, which turns screenshots off.',
  },
  {
    term: 'What stays black',
    text: 'Password, one-time code, card and address fields, fields with something shaped like a token or key, embedded plugins and parts from sites you have not allowed. Everything else is visible, confidential data too.',
  },
  {
    term: 'Before it clicks',
    text: 'You see a close-up of the spot and allow it once or for 15 minutes on this site. Your approval is the only check.',
  },
  {
    term: 'What is captured',
    text: 'The visible part of one tab, each time the agent asks for a picture. Not other tabs, apps or your desktop, and not a recording.',
  },
];

const SCREENS_CONDITIONS: readonly {
  id: ScreensCondition;
  text: string;
  fix: string;
  met: (settings: BrowserSettings) => boolean;
}[] = [
  {
    id: 'level',
    text: 'Needs Browse and act',
    fix: 'Change level',
    met: (settings) => settings.level === 'act',
  },
  {
    id: 'screenshot',
    text: 'Needs "Screenshots of added tabs"',
    fix: 'Turn on',
    met: (settings) => settings.screenshot,
  },
];

const NOT_COVERED: readonly { title: string; items: readonly string[] }[] = [
  {
    title: 'Pages can mislead the agent',
    items: [
      'A page, or text in a picture of it, can be written to mislead the agent.',
      'With Browse and act, a page can lead the agent to click or type something you did not ask for. Your approval is the check; on Relaxed and on sites where the agent acts without asking, some actions run without it.',
      'A page can open new tabs or move to another site on its own. The agent stops reading a tab when it leaves the sites you allowed.',
      "Speedwave's extension, not the browser, keeps the agent inside the Speedwave tab group.",
    ],
  },
  {
    title: 'What reaches the AI model',
    items: [
      'What the agent reads becomes part of the conversation. Other tools (web fetch, commands, other integrations) can send it elsewhere. No browser level blocks that.',
      'Password fields and saved passwords are hidden from the agent, and text that looks like a token or key is masked. Other text on the page is not.',
      'A page can show a token or key in a format Speedwave does not recognise. The agent could use it outside the browser.',
      'A picture of a tab shows confidential data visible on the page, and tokens and keys in it are not masked as they are in page text.',
    ],
  },
  {
    title: 'Approvals and actions',
    items: [
      '"Allow on this site for 15 minutes" covers every conversation of this project and stays valid when you pause and resume the agent.',
      'The agent recognises buttons that create tokens, keys or invitations by their labels. A button without such a label counts as an ordinary click.',
      'With "Show what the agent does" off, the agent acts in tabs you are not looking at, also while your screen is locked.',
      'An Office Script the agent runs can change the whole workbook and send its data to the internet. On Relaxed and on sites where the agent acts without asking, it can run one without your approval.',
      'Another extension, such as a password manager, can pause the agent on a page.',
    ],
  },
  {
    title: 'Sites that work from screenshots',
    items: [
      'Form fields and the canvas are visible in the picture. A secret in a shape Speedwave does not recognise, such as a database password in a plain text field, reaches the model.',
      'A password box that a site draws on its canvas is not hidden.',
      'The site can redraw its canvas between your approval and the click, so the click lands on what is drawn then.',
      'While an approval lasts, a point the agent misjudges clicks another cell without asking you.',
    ],
  },
];

/** Browser settings of one project. */
@Component({
  selector: 'app-browser-settings',
  imports: [NgTemplateOutlet, IconComponent, ToggleComponent, IntegrationAccessComponent],
  changeDetection: ChangeDetectionStrategy.OnPush,
  host: { class: 'block' },
  template: `
    @let current = view();
    @if (current !== null) {
      <div data-testid="browser-settings">
        <div class="browser-summary" role="status" data-testid="browser-summary">
          <span class="mr-1 text-[12px] text-[var(--ink-dim)]" data-testid="browser-summary-lead">{{
            summaryLead()
          }}</span>
          <span
            class="mr-1 text-[13px] font-semibold text-[var(--ink)]"
            data-testid="browser-summary-level"
            >{{ levelLabel(summaryLevel()) }}</span
          >
          @if (summaryLevel() === 'act') {
            <span class="pill">asks: {{ consentShort(current.settings.consent) }}</span>
          }
          @let opensPages = summaryLevel() !== 'view';
          @if (opensPages) {
            <span class="pill">{{ siteCount(current.settings.allowlist.length) }}</span>
          }
          @if (summaryLevel() === 'act' && trustedCount() > 0) {
            <span class="pill amber" data-testid="browser-summary-trusted"
              >{{ trustedCount() }} without asking</span
            >
          }
          @if (opensPages) {
            <span class="pill">{{
              current.settings.sites === 'ask' ? 'asks about new sites' : 'listed sites only'
            }}</span>
          }
          @if (current.settings.screenshot) {
            <span class="pill">screenshots on</span>
          }
          @if (screensOn()) {
            <span class="pill amber" data-testid="browser-summary-screens">
              <app-icon name="screen" class="h-[11px] w-[11px]" />
              works from screenshots on {{ siteCount(current.screenshot_sites.length) }}
            </span>
          }
          @if (summaryReason(); as reason) {
            <span class="browser-lock" data-testid="browser-summary-reason">
              <app-icon name="lock" class="h-3 w-3" />
              {{ reason }}
            </span>
          }
        </div>

        <section
          class="browser-section"
          aria-labelledby="browser-access-title"
          data-testid="browser-access"
        >
          <div class="mb-3.5 flex items-baseline gap-2">
            <h3 id="browser-access-title" class="text-[13px] font-semibold text-[var(--ink)]">
              Access
            </h3>
            <p class="text-[12px] text-[var(--ink-mute)]">
              What the agent can do in your browser for this project.
            </p>
          </div>
          <app-integration-access
            [project]="project()"
            [service]="browserService"
            displayName="Browser"
            (saved)="reload()"
          />
          @if (current.read_only !== null) {
            <p class="browser-note" data-testid="browser-level-status">
              <app-icon name="lock" class="mt-0.5 h-3.5 w-3.5 text-[var(--ink-mute)]" />
              @if (current.read_only === 'project') {
                <span
                  >Read-only is on (<a
                    [href]="'/settings#' + settingsSection"
                    (click)="openSettings($event, settingsSection)"
                    class="text-inherit underline decoration-current/40 underline-offset-2 hover:decoration-current focus-visible:rounded-sm focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-current"
                    data-testid="browser-level-settings-link"
                    >for this project</a
                  >). Your saved level, {{ levelLabel(current.settings.level) }}, applies again when
                  you turn it off.</span
                >
              } @else {
                <span
                  >Read-only is on ({{ readOnlyReason(current.read_only) }}). Your saved level,
                  {{ levelLabel(current.settings.level) }}, applies again when you turn it
                  off.</span
                >
              }
            </p>
          }
          <fieldset
            data-testid="browser-level"
            class="browser-levels mt-4"
            [class.locked]="current.read_only !== null"
            [disabled]="current.read_only !== null"
          >
            <legend class="mb-2 text-[12px] text-[var(--ink-dim)]">Level</legend>
            @for (level of levels; track level.value) {
              @let selected = shownLevel() === level.value;
              <div
                class="browser-opt"
                [attr.data-selected]="selected"
                [attr.data-testid]="'browser-level-' + level.value + '-card'"
              >
                <label class="browser-opt-head">
                  <input
                    type="radio"
                    name="browser-level"
                    class="browser-opt-radio"
                    [value]="level.value"
                    [checked]="selected"
                    [disabled]="
                      busy() || aboveOrganization(level.value) || actUnavailable(level.value)
                    "
                    [attr.data-testid]="'browser-level-' + level.value"
                    (change)="onLevel(level.value)"
                  />
                  <span
                    class="browser-opt-title"
                    [attr.data-testid]="'browser-level-' + level.value + '-label'"
                    >{{ level.label }}</span
                  >
                  <span>
                    @if (levelState(level.value); as state) {
                      <span
                        class="pill"
                        [class.green]="state === 'on'"
                        [class.amber]="state === 'not on yet'"
                        [attr.data-testid]="'browser-level-' + level.value + '-state'"
                        >{{ state }}</span
                      >
                    }
                  </span>
                  <span class="browser-opt-desc">{{ level.description }}</span>
                  <span class="browser-opt-caps">
                    @for (cap of level.caps; track cap) {
                      <span class="browser-cap">{{
                        level.value === 'view' ? cap : '+ ' + cap
                      }}</span>
                    }
                  </span>
                  @if (aboveOrganization(level.value)) {
                    <span class="browser-opt-foot browser-lock" data-testid="browser-level-org">
                      <app-icon name="lock" class="h-3 w-3" />
                      Your organization allows at most
                      {{ levelLabel(current.organization.max_level) }}.
                    </span>
                  } @else if (level.value === 'act' && extensionTooOld()) {
                    <span class="browser-opt-foot browser-lock" data-testid="browser-level-update">
                      Update the Speedwave extension to let the agent act.
                    </span>
                  }
                </label>
                @if (level.value === 'act' && selected && actBodyShown()) {
                  @if (actPrompt(); as prompt) {
                    <div
                      class="browser-opt-body browser-opt-confirm"
                      role="group"
                      aria-labelledby="browser-act-title"
                      data-testid="browser-act-prompt"
                    >
                      <p id="browser-act-title" class="browser-confirm-title">
                        <app-icon name="alert-triangle" class="h-3.5 w-3.5 text-[var(--amber)]" />
                        Confirm to let the agent act as you
                      </p>
                      <ul class="list-disc space-y-0.5 pl-4 text-[12px] text-[var(--ink-dim)]">
                        <li>
                          It clicks, types, submits forms and uploads project files on the allowed
                          sites, signed in as you.
                        </li>
                        <li>
                          It asks you in the Speedwave panel in your browser, as often as you choose
                          below.
                        </li>
                        <li>
                          Signing in, one-time codes, payments, CAPTCHAs and granting access always
                          stay with you.
                        </li>
                      </ul>
                      <fieldset class="grid gap-1.5">
                        <legend class="mb-1.5 text-[12px] font-medium text-[var(--ink)]">
                          Ask before acting
                        </legend>
                        <div class="browser-segmented">
                          @for (mode of consentModes; track mode.value) {
                            <label>
                              <input
                                type="radio"
                                name="browser-act-consent"
                                class="sr-only"
                                [value]="mode.value"
                                [checked]="prompt.consent === mode.value"
                                [disabled]="relaxedLocked(mode.value)"
                                [attr.data-testid]="'browser-act-consent-' + mode.value"
                                (change)="actPrompt.set({ consent: mode.value })"
                              />
                              <span>{{ mode.label }}</span>
                            </label>
                          }
                        </div>
                        <p class="text-[11.5px] text-[var(--ink-dim)]">
                          {{ consentHelp(prompt.consent) }}
                        </p>
                        @if (!current.organization.relaxed) {
                          <p class="browser-lock" data-testid="browser-act-consent-org">
                            <app-icon name="lock" class="h-3 w-3" />
                            Your organization allows only Careful.
                          </p>
                        }
                      </fieldset>
                      <div class="flex gap-2">
                        <button
                          type="button"
                          class="browser-btn browser-btn-primary"
                          [disabled]="busy()"
                          data-testid="browser-act-turn-on"
                          (click)="confirmAct()"
                        >
                          Turn on Browse and act
                        </button>
                        <button
                          type="button"
                          class="browser-btn"
                          [disabled]="busy()"
                          data-testid="browser-act-cancel"
                          (click)="cancelAct()"
                        >
                          Keep {{ levelLabel(current.settings.level) }}
                        </button>
                      </div>
                    </div>
                  } @else {
                    <div class="browser-opt-body">
                      <fieldset class="grid gap-1.5" data-testid="browser-consent">
                        <legend class="mb-1.5 text-[12px] font-medium text-[var(--ink)]">
                          Ask before acting
                        </legend>
                        <div class="browser-segmented">
                          @for (mode of consentModes; track mode.value) {
                            <label>
                              <input
                                type="radio"
                                name="browser-consent"
                                class="sr-only"
                                [value]="mode.value"
                                [checked]="current.settings.consent === mode.value"
                                [disabled]="busy() || relaxedLocked(mode.value)"
                                [attr.data-testid]="'browser-consent-' + mode.value"
                                (change)="saveWith({ consent: mode.value })"
                              />
                              <span>{{ mode.label }}</span>
                            </label>
                          }
                        </div>
                        <p class="text-[11.5px] text-[var(--ink-mute)]">
                          {{ consentHelp(current.settings.consent) }}
                        </p>
                        @if (!current.organization.relaxed) {
                          <p class="browser-lock" data-testid="browser-consent-org">
                            <app-icon name="lock" class="h-3 w-3" />
                            Your organization allows only Careful.
                          </p>
                        }
                      </fieldset>
                      <div
                        class="flex items-start justify-between gap-4"
                        data-testid="browser-show-actions-row"
                      >
                        <div>
                          <div class="text-[12px] font-medium text-[var(--ink)]">
                            Show what the agent does
                          </div>
                          <p class="mt-0.5 text-[11.5px] text-[var(--ink-mute)]">
                            Brings the tab to the front and marks the spot before each action. Off:
                            the agent works in background tabs, also while your screen is locked.
                          </p>
                        </div>
                        <app-toggle
                          testId="browser-show-actions"
                          ariaLabel="Show what the agent does"
                          [checked]="current.settings.show_actions"
                          [disabled]="busy()"
                          (changed)="onShowActions($event)"
                        />
                      </div>
                    </div>
                  }
                }
              </div>
            }
          </fieldset>
        </section>

        @if (shownLevel() !== 'view') {
          <section
            class="browser-section"
            aria-labelledby="browser-sites-title"
            data-testid="browser-sites"
          >
            <h3 id="browser-sites-title" class="mb-3.5 text-[13px] font-semibold text-[var(--ink)]">
              Sites
            </h3>
            <fieldset class="browser-sites-mode" data-testid="browser-sites-mode">
              <div>
                <legend class="text-[12.5px] text-[var(--ink)]">New sites</legend>
                @if (current.settings.sites === 'ask') {
                  <p
                    class="mt-0.5 text-[11.5px] text-[var(--ink-mute)]"
                    data-testid="browser-sites-ask-help"
                  >
                    When the agent needs a site not on the list, it asks you in the Speedwave panel
                    in your browser. Approving adds the site here.
                  </p>
                } @else {
                  <p
                    class="mt-0.5 text-[11.5px] text-[var(--ink-mute)]"
                    data-testid="browser-sites-list-help"
                  >
                    The agent works only on the sites below. It does not ask about others.
                  </p>
                }
              </div>
              <div class="browser-segmented shrink-0">
                @for (mode of sitesModes; track mode.value) {
                  <label>
                    <input
                      type="radio"
                      name="browser-sites"
                      class="sr-only"
                      [value]="mode.value"
                      [checked]="current.settings.sites === mode.value"
                      [disabled]="busy()"
                      [attr.data-testid]="'browser-sites-' + mode.value"
                      (change)="saveWith({ sites: mode.value })"
                    />
                    <span>{{ mode.label }}</span>
                  </label>
                }
              </div>
            </fieldset>

            <dl class="browser-legend" data-testid="browser-sites-legend">
              <dt>Opens any page</dt>
              <dd>
                The agent can open addresses it writes itself on this site, so text from the
                conversation can end up in one. Off: it follows links, and on an exact site also
                opens the start page. On for each exact site you add here.
              </dd>
              @if (trustedColumn()) {
                <dt>Acts without asking</dt>
                <dd>
                  Typing, clicking and submitting on this site run without your approval. Deleting
                  with a delete button still asks; clearing text with keys counts as typing. Text on
                  the site can steer the agent.
                </dd>
              }
            </dl>

            <div data-testid="browser-allowlist">
              <div class="mb-2 flex flex-wrap items-center gap-2">
                <input
                  type="text"
                  class="browser-input flex-[1_1_260px]"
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
                  class="browser-btn browser-btn-primary"
                  data-testid="browser-site-add"
                  [disabled]="busy() || draft().trim() === '' || atSiteLimit()"
                  (click)="addSite()"
                >
                  Add site
                </button>
              </div>
              @for (shortened of current.shortened_sites; track shortened.site) {
                <p
                  class="mb-2 text-[11.5px] text-[var(--ink-mute)]"
                  role="status"
                  data-testid="browser-site-saved-as"
                >
                  Saved as {{ shortened.site }}.
                  @if (shortened.path_dropped) {
                    Sites are saved without a path, so the agent can open any page of this site.
                  }
                </p>
              }
              @if (trustedColumn() && !current.organization.trusted_sites) {
                <p class="browser-lock mb-2" data-testid="browser-trusted-org">
                  <app-icon name="lock" class="h-3 w-3" />
                  Your organization does not allow sites where the agent acts without asking.
                </p>
              }
              <div class="browser-list-head" data-testid="browser-site-list-head">
                @if (current.settings.allowlist.length > filterThreshold) {
                  <input
                    type="text"
                    class="browser-input w-[180px] font-sans"
                    placeholder="Filter sites"
                    aria-label="Filter sites"
                    data-testid="browser-site-filter"
                    [value]="filter()"
                    (input)="onFilter($event)"
                  />
                }
                <span class="browser-site-count" data-testid="browser-site-count"
                  >{{ current.settings.allowlist.length }} of {{ maxSites }} sites</span
                >
              </div>
              @if (current.settings.allowlist.length === 0 && removed() === null) {
                <p
                  class="rounded border border-[var(--line)] p-4 text-center text-[12px] text-[var(--ink-mute)]"
                  data-testid="browser-sites-empty"
                >
                  {{
                    current.settings.sites === 'ask'
                      ? 'No sites yet. The agent asks you about the first one it needs.'
                      : 'No sites yet. The agent cannot open pages until you add one.'
                  }}
                </p>
              } @else {
                <div
                  class="browser-table-wrap"
                  [class.scroll]="current.settings.allowlist.length > scrollThreshold"
                >
                  <table class="browser-sites-table" data-testid="browser-sites-table">
                    <thead>
                      <tr>
                        <th>Site</th>
                        <th class="c">Opens any page</th>
                        @if (trustedColumn()) {
                          <th class="c">Acts without asking</th>
                        }
                        <th class="x"><span class="sr-only">Remove</span></th>
                      </tr>
                    </thead>
                    <tbody>
                      @for (row of siteRows(); track row.rule.site) {
                        @if (row.removed) {
                          <tr class="removed" data-testid="browser-site-removed">
                            <td [attr.colspan]="trustedColumn() ? 4 : 3">
                              Removed <span class="mono">{{ row.rule.site }}</span>.
                              <button
                                type="button"
                                class="browser-btn browser-btn-ghost ml-2"
                                [disabled]="busy()"
                                data-testid="browser-site-undo"
                                (click)="undoRemove()"
                              >
                                Undo
                              </button>
                            </td>
                          </tr>
                        } @else {
                          @let rule = row.rule;
                          @let wildcard = isWildcard(rule);
                          <tr [attr.data-testid]="'browser-site-row-' + rule.site">
                            <td>
                              <div class="browser-site">
                                <span class="browser-site-fav">{{ siteLetter(rule.site) }}</span>
                                <span class="browser-site-addr"
                                  ><span class="browser-site-scheme">{{
                                    siteScheme(rule.site)
                                  }}</span
                                  >{{ siteHost(rule.site) }}</span
                                >
                                @if (wildcard) {
                                  <span class="pill">all subdomains</span>
                                }
                                @if (rule.work_from_screenshots) {
                                  @let screensActive = current.screenshot_sites.includes(rule.site);
                                  <span
                                    class="browser-badge-screen"
                                    [class.off]="!screensActive"
                                    [attr.title]="
                                      screensActive
                                        ? 'The agent works from screenshots on this site'
                                        : null
                                    "
                                    [attr.data-testid]="'browser-site-screens-' + rule.site"
                                  >
                                    <app-icon name="screen" class="h-2.5 w-2.5" />
                                    {{
                                      screensActive
                                        ? 'from screenshots'
                                        : 'from screenshots, off now'
                                    }}
                                  </span>
                                }
                              </div>
                            </td>
                            <td class="c browser-toggle-cell" data-label="Opens any page">
                              <span class="browser-cell">
                                <app-toggle
                                  [testId]="'browser-site-build-urls-' + rule.site"
                                  [ariaLabel]="'Opens any page on ' + rule.site"
                                  [checked]="rule.build_urls"
                                  [disabled]="busy() || (wildcard && !rule.build_urls)"
                                  (changed)="onBuildUrls(rule, $event)"
                                />
                                @if (wildcard) {
                                  <span class="browser-na" [attr.title]="buildUrlsWildcardRule"
                                    >exact sites only</span
                                  >
                                }
                              </span>
                            </td>
                            @if (trustedColumn()) {
                              <td class="c browser-toggle-cell" data-label="Acts without asking">
                                <span class="browser-cell">
                                  <app-toggle
                                    [testId]="'browser-site-trusted-' + rule.site"
                                    [ariaLabel]="'Acts without asking on ' + rule.site"
                                    [checked]="rule.trusted"
                                    [disabled]="busy() || trustedLocked(rule)"
                                    [disabledTitle]="
                                      rule.work_from_screenshots ? trustedScreensRule : ''
                                    "
                                    (changed)="onTrusted(rule, $event)"
                                  />
                                  @if (wildcard) {
                                    <span class="browser-na" [attr.title]="trustedWildcardRule"
                                      >exact sites only</span
                                    >
                                  }
                                </span>
                              </td>
                            }
                            <td class="c">
                              <button
                                type="button"
                                class="browser-btn browser-btn-ghost browser-btn-icon"
                                [disabled]="busy()"
                                [attr.aria-label]="'Remove ' + rule.site"
                                title="Remove"
                                [attr.data-testid]="'browser-site-remove-' + rule.site"
                                (click)="removeSite(rule)"
                              >
                                <app-icon name="trash" class="h-3.5 w-3.5" />
                              </button>
                            </td>
                          </tr>
                        }
                      } @empty {
                        <tr>
                          <td
                            [attr.colspan]="trustedColumn() ? 4 : 3"
                            class="text-center text-[var(--ink-mute)]"
                            data-testid="browser-site-no-match"
                          >
                            No site matches "{{ filter() }}".
                          </td>
                        </tr>
                      }
                    </tbody>
                  </table>
                </div>
              }
            </div>
          </section>
        }

        <section
          class="browser-section"
          aria-labelledby="browser-agent-sees-title"
          data-testid="browser-agent-sees"
        >
          <div class="mb-3.5 flex items-baseline gap-2">
            <h3 id="browser-agent-sees-title" class="text-[13px] font-semibold text-[var(--ink)]">
              What the agent sees
            </h3>
            <p class="text-[12px] text-[var(--ink-mute)]">
              Pictures of tabs, and pages it does not read.
            </p>
          </div>
          <div class="flex items-start justify-between gap-4" data-testid="browser-screenshot-row">
            <div>
              <div class="text-[12.5px] text-[var(--ink)]">Screenshots of added tabs</div>
              @if (current.pii_policy_active) {
                <p
                  class="mt-0.5 text-[11.5px] text-[var(--ink-mute)]"
                  data-testid="browser-screenshot-pii"
                >
                  Screenshots are off while this project's PII policy is on. Change it in
                  <a
                    [href]="'/settings#' + securitySection"
                    (click)="openSettings($event, securitySection)"
                    class="text-inherit underline decoration-current/40 underline-offset-2 hover:decoration-current focus-visible:rounded-sm focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-current"
                    data-testid="browser-screenshot-pii-link"
                    >Security settings</a
                  >.
                </p>
              } @else {
                <p class="mt-0.5 text-[11.5px] text-[var(--ink-mute)]">
                  Lets the agent take a picture of a tab, to see its layout. Form fields, apps drawn
                  as one image, embedded plugins and parts from sites you have not allowed are
                  black. The rest goes to the AI model, and tokens and keys in it are not masked as
                  they are in page text.
                </p>
              }
            </div>
            <app-toggle
              testId="browser-screenshot"
              ariaLabel="Screenshots of added tabs"
              [checked]="current.settings.screenshot"
              [disabled]="busy() || current.pii_policy_active"
              (changed)="onScreenshot($event)"
            />
          </div>

          @let screensLockReason = screensLock();
          @let flagged = screensSites();
          @if (shownLevel() === 'act' || flagged.length > 0 || screensOpen()) {
            <div class="browser-sc" [class.on]="screensOn()" data-testid="browser-screens">
              <div class="browser-sc-head">
                <app-icon name="screen" class="browser-sc-icon h-4 w-4" />
                <div class="browser-sc-title" data-testid="browser-screens-title">
                  Work from screenshots
                  @if (screensLockReason) {
                    <span class="browser-lock" data-testid="browser-screens-lock">
                      <app-icon name="lock" class="h-3 w-3" />
                      {{ screensLockReason }}
                    </span>
                  } @else if (flagged.length === 0) {
                    <span class="pill">off</span>
                  } @else if (screensOn()) {
                    <span class="pill amber"
                      >on for {{ siteCount(current.screenshot_sites.length) }}</span
                    >
                  } @else {
                    <span class="pill amber">not working yet</span>
                  }
                </div>
                <div>
                  @if (!screensLockReason) {
                    @if (screensOpen()) {
                      <button
                        type="button"
                        class="browser-btn browser-btn-ghost"
                        data-testid="browser-screens-cancel"
                        (click)="closeScreens()"
                      >
                        Close
                      </button>
                    } @else {
                      <button
                        type="button"
                        class="browser-btn"
                        data-testid="browser-screens-setup"
                        [disabled]="busy()"
                        (click)="openScreens()"
                      >
                        {{ flagged.length > 0 ? 'Add a site' : 'Set up' }}
                      </button>
                    }
                  }
                </div>
                <p class="browser-sc-desc" data-testid="browser-screens-desc">
                  Only for apps drawn as one image, like Excel Online, Google Sheets or a graphic
                  editor. On the sites you choose, the agent also sees that image and most form
                  fields, and clicks and types in the picture. Riskier than Browse and act alone,
                  which fits every other page.
                </p>
              </div>
              @if (!screensLockReason && (flagged.length > 0 || screensOpen())) {
                <div class="browser-sc-body">
                  @if (screensMissing().length > 0) {
                    <ul class="browser-checklist" data-testid="browser-screens-conditions">
                      @for (condition of screensMissing(); track condition.id) {
                        <li>
                          <app-icon name="alert-triangle" class="h-3.5 w-3.5 text-[var(--amber)]" />
                          <span>{{ condition.text }}</span>
                          <button
                            type="button"
                            class="browser-btn"
                            [disabled]="busy()"
                            [attr.data-testid]="'browser-screens-fix-' + condition.id"
                            (click)="fixScreens(condition.id)"
                          >
                            {{ condition.fix }}
                          </button>
                        </li>
                      }
                    </ul>
                  }
                  @if (flagged.length > 0) {
                    <div class="browser-sc-sites">
                      @for (site of flagged; track site) {
                        <div
                          class="browser-sc-site"
                          [attr.data-testid]="'browser-screens-on-' + site"
                        >
                          <span class="browser-site-fav">{{ siteLetter(site) }}</span>
                          <span class="browser-site-addr min-w-0 flex-1">{{ siteHost(site) }}</span>
                          <button
                            type="button"
                            class="browser-btn"
                            [disabled]="busy()"
                            [attr.data-testid]="'browser-screens-off-' + site"
                            (click)="turnScreensOff(site)"
                          >
                            Turn off
                          </button>
                        </div>
                      }
                    </div>
                    @if (!screensOpen()) {
                      <details class="browser-sc-more" data-testid="browser-screens-more">
                        <summary>How the screenshots work</summary>
                        <ng-container *ngTemplateOutlet="screensFactsList" />
                      </details>
                    }
                  }
                  @if (screensOpen()) {
                    <ng-container
                      *ngTemplateOutlet="
                        screensFactsList;
                        context: { testId: 'browser-screens-facts' }
                      "
                    />
                    <div>
                      <div class="browser-sc-add">
                        @if (screensRequested(); as requested) {
                          <input
                            type="text"
                            class="browser-input browser-sc-site-field"
                            aria-label="Site"
                            readonly
                            data-testid="browser-screens-requested"
                            [value]="requested"
                          />
                        } @else {
                          <select
                            class="browser-input browser-sc-site-field"
                            aria-label="Site"
                            data-testid="browser-screens-site"
                            (change)="onScreensPick($event)"
                          >
                            <option value="" [selected]="screensPick() === ''">
                              Choose a site
                            </option>
                            @for (option of screensOptions(); track option.site) {
                              <option
                                [value]="option.site"
                                [disabled]="option.reason !== ''"
                                [selected]="option.site === screensPick()"
                              >
                                {{ siteHost(option.site)
                                }}{{ option.reason === '' ? '' : ' (' + option.reason + ')' }}
                              </option>
                            }
                            <option [value]="otherSite" [selected]="screensPick() === otherSite">
                              Other site…
                            </option>
                          </select>
                          @if (screensPick() === otherSite) {
                            <input
                              type="text"
                              class="browser-input"
                              placeholder="https://example.com"
                              aria-label="Site address"
                              data-testid="browser-screens-other"
                              [value]="screensOther()"
                              [disabled]="busy()"
                              (input)="onScreensOther($event)"
                              (keydown.enter)="turnScreensOn()"
                            />
                          }
                        }
                        <button
                          type="button"
                          class="browser-btn browser-btn-primary"
                          data-testid="browser-screens-turn-on"
                          [disabled]="
                            busy() || screensMissing().length > 0 || screensTarget() === ''
                          "
                          (click)="turnScreensOn()"
                        >
                          Turn on for this site
                        </button>
                      </div>
                      @if (screensAdds()) {
                        <p class="browser-sc-note" data-testid="browser-screens-adds">
                          Also adds this site to your list.
                        </p>
                      }
                    </div>
                  }
                </div>
              }
            </div>
          }

          <div class="mt-[18px]" data-testid="browser-sensitive-pages">
            <div class="text-[12.5px] text-[var(--ink)]">Sensitive pages</div>
            <p class="mt-0.5 text-[11.5px] text-[var(--ink-mute)]">
              The agent does not read these pages or act on them. Anything there you do yourself.
              Token and account settings pages of GitLab and GitHub are blocked already. Use
              patterns such as
              <span class="mono">hr.example.com/salaries/*</span>.
            </p>
            @if (
              current.organization.sensitive_pages.length +
                current.settings.sensitive_pages.length >
              0
            ) {
              <ul class="browser-plist">
                @for (page of current.organization.sensitive_pages; track page) {
                  <li [attr.data-testid]="'browser-sensitive-org-' + page">
                    <span class="min-w-0 flex-1 break-all text-[var(--ink)]">{{ page }}</span>
                    <span class="browser-lock shrink-0 font-sans">
                      <app-icon name="lock" class="h-3 w-3" />
                      Set by your organization
                    </span>
                  </li>
                }
                @for (page of current.settings.sensitive_pages; track page) {
                  <li [attr.data-testid]="'browser-sensitive-row-' + page">
                    <span class="min-w-0 flex-1 break-all text-[var(--ink)]">{{ page }}</span>
                    <button
                      type="button"
                      class="browser-btn browser-btn-ghost browser-btn-icon shrink-0"
                      [disabled]="busy()"
                      [attr.aria-label]="'Remove ' + page"
                      title="Remove"
                      [attr.data-testid]="'browser-sensitive-remove-' + page"
                      (click)="removePage(page)"
                    >
                      <app-icon name="trash" class="h-3.5 w-3.5" />
                    </button>
                  </li>
                }
              </ul>
            }
            <div class="mt-2 flex flex-wrap items-center gap-2">
              <input
                type="text"
                class="browser-input flex-[1_1_260px]"
                placeholder="hr.example.com/salaries/*"
                aria-label="Sensitive page to add"
                data-testid="browser-sensitive-input"
                [value]="pageDraft()"
                [disabled]="busy()"
                (input)="onPageDraft($event)"
                (keydown.enter)="addPage()"
              />
              <button
                type="button"
                class="browser-btn"
                data-testid="browser-sensitive-add"
                [disabled]="busy() || pageDraft().trim() === ''"
                (click)="addPage()"
              >
                Add page
              </button>
            </div>
          </div>
        </section>

        <div class="browser-section">
          <details
            class="browser-limits rounded border border-[var(--line)]"
            data-testid="browser-not-covered"
          >
            <summary>
              <app-icon
                name="chevron-right"
                class="browser-limits-chevron h-3 w-3 text-[var(--ink-mute)]"
              />
              What these settings do not protect against
            </summary>
            <div class="pb-3 pl-8 pr-3 text-[12px] text-[var(--ink-dim)]">
              @for (group of notCovered; track group.title) {
                <h4 class="mb-1 font-medium text-[var(--ink)]">{{ group.title }}</h4>
                <ul class="mb-3 list-disc space-y-1 pl-4">
                  @for (item of group.items; track item) {
                    <li>{{ item }}</li>
                  }
                </ul>
              }
              <p data-testid="browser-not-covered-closing">
                To reduce the risk: add only the sites the project needs, use a separate browser
                profile without your personal accounts, and keep other integrations read-only while
                the agent works with sensitive pages. On a Mac managed by your organization,
                Microsoft Single Sign On can sign a separate browser profile in to your work
                account. Use the agent on a client's systems only where the client's AI rules allow
                it.
              </p>
            </div>
          </details>
        </div>
      </div>
    }
    @if (error()) {
      <p class="mt-2 text-[12px] text-red-300" role="alert" data-testid="browser-settings-error">
        {{ error() }}
      </p>
    }
    <ng-template #screensFactsList let-testId="testId">
      <dl class="browser-facts" [attr.data-testid]="testId">
        @for (fact of screensFacts; track fact.term) {
          <dt>{{ fact.term }}</dt>
          <dd>{{ fact.text }}</dd>
        }
      </dl>
    </ng-template>
  `,
})
export class BrowserSettingsComponent {
  readonly project = input<string | null>(null);
  readonly link = input<BrowserLink>('connected');

  protected readonly levels = LEVELS;
  protected readonly consentModes = CONSENT_MODES;
  protected readonly sitesModes = SITES_MODES;
  protected readonly notCovered = NOT_COVERED;
  protected readonly browserService = BROWSER_SERVICE;
  protected readonly settingsSection = READ_ONLY_SECTION_ID;
  protected readonly securitySection = SECURITY_SECTION_ID;
  protected readonly view = signal<BrowserSettingsView | null>(null);
  protected readonly busy = signal(false);
  protected readonly error = signal('');
  protected readonly draft = signal('');
  protected readonly pageDraft = signal('');
  protected readonly actPrompt = signal<{ consent: BrowserConsentMode } | null>(null);
  protected readonly filter = signal('');
  protected readonly removed = signal<{ rule: BrowserSiteRule; index: number } | null>(null);
  protected readonly maxSites = MAX_SITE_RULES;
  protected readonly filterThreshold = FILTER_THRESHOLD;
  protected readonly scrollThreshold = SCROLL_THRESHOLD;
  protected readonly buildUrlsWildcardRule = BUILD_URLS_WILDCARD_RULE;
  protected readonly trustedWildcardRule = TRUSTED_WILDCARD_RULE;
  protected readonly trustedScreensRule = TRUSTED_SCREENS_RULE;
  protected readonly screensFacts = SCREENS_FACTS;
  protected readonly otherSite = OTHER_SITE;
  protected readonly screensOpen = signal(false);
  protected readonly screensPick = signal('');
  protected readonly screensOther = signal('');

  private readonly tauri = inject(TauriService);
  private readonly router = inject(Router);
  private readonly screensRequests = inject(BrowserScreenshotsRequestService);
  protected readonly screensRequested = computed(() => {
    const request = this.screensRequests.request();
    return request !== null && request.project === this.project() ? request.origin : null;
  });
  private undoTimer: ReturnType<typeof setTimeout> | undefined;
  private shownLink: BrowserLink | null = null;

  /** Reloads the settings when the project or the browser connection changes. */
  constructor() {
    effect(() => {
      const project = this.project();
      untracked(() => {
        this.view.set(null);
        this.error.set('');
        this.draft.set('');
        this.pageDraft.set('');
        this.actPrompt.set(null);
        this.filter.set('');
        this.screensOpen.set(false);
        this.screensOther.set('');
        this.clearRemoved();
        if (project) void this.load(project);
      });
    });
    effect(() => {
      const requested = this.screensRequested();
      untracked(() => {
        if (requested !== null) this.openScreens();
      });
    });
    effect(() => {
      const link = this.link();
      untracked(() => {
        const changed = this.shownLink !== null && this.shownLink !== link;
        this.shownLink = link;
        if (changed) this.reload();
      });
    });
    inject(DestroyRef).onDestroy(() => clearTimeout(this.undoTimer));
  }

  protected reload(): void {
    const project = this.project();
    if (project) void this.load(project);
  }

  protected summaryReason(): string | null {
    const current = this.view();
    if (!current) return null;
    if (current.read_only !== null) return SUMMARY_READ_ONLY[current.read_only];
    if (this.aboveOrganization(current.settings.level)) return 'capped by your organization';
    if (current.settings.level === 'act' && this.extensionTooOld()) {
      return 'the Speedwave extension needs an update to act';
    }
    return null;
  }

  protected summaryLead(): string {
    return SUMMARY_LEADS[this.link()];
  }

  protected summaryLevel(): BrowserLevel {
    const current = this.view();
    if (!current) return 'view';
    if (this.link() === 'connected') return current.effective_level;
    if (current.read_only !== null) return 'view';
    return this.aboveOrganization(current.settings.level)
      ? current.organization.max_level
      : current.settings.level;
  }

  protected trustedCount(): number {
    const view = this.view();
    if (!view?.organization.trusted_sites) return 0;
    return view.settings.allowlist.filter((rule) => rule.trusted).length;
  }

  protected extensionTooOld(): boolean {
    return this.link() === 'connected' && this.view()?.act_available === false;
  }

  protected actBodyShown(): boolean {
    return this.view()?.read_only === null && !this.aboveOrganization('act');
  }

  protected consentShort(mode: BrowserConsentMode): string {
    return mode === 'careful' ? 'Careful' : 'Relaxed';
  }

  protected readOnlyReason(cause: BrowserReadOnlyCause): string {
    return READ_ONLY_REASONS[cause];
  }

  protected openSettings(event: Event, section: string): void {
    event.preventDefault();
    void this.router.navigate(['/settings'], { fragment: section });
  }

  protected aboveOrganization(level: BrowserLevel): boolean {
    const cap = this.view()?.organization.max_level ?? 'act';
    return LEVEL_ORDER.indexOf(level) > LEVEL_ORDER.indexOf(cap);
  }

  protected actUnavailable(level: BrowserLevel): boolean {
    const current = this.view();
    return (
      level === 'act' && !!current && this.extensionTooOld() && current.settings.level !== 'act'
    );
  }

  protected relaxedLocked(mode: BrowserConsentMode): boolean {
    return mode === 'relaxed' && !!this.view()?.locks.relaxed;
  }

  protected onLevel(level: BrowserLevel): void {
    const current = this.view();
    if (!current) return;
    if (level !== 'act' || current.settings.level === 'act') {
      this.actPrompt.set(null);
      void this.saveWith({ level });
      return;
    }
    this.actPrompt.set({ consent: 'careful' });
  }

  protected async confirmAct(): Promise<void> {
    const prompt = this.actPrompt();
    if (!prompt) return;
    const saved = await this.saveWith({ level: 'act', consent: prompt.consent });
    if (saved) this.actPrompt.set(null);
  }

  protected cancelAct(): void {
    this.actPrompt.set(null);
  }

  protected shownLevel(): BrowserLevel | null {
    if (this.actPrompt()) return 'act';
    return this.view()?.settings.level ?? null;
  }

  protected levelState(level: BrowserLevel): LevelState | null {
    const current = this.view();
    if (!current) return null;
    if (this.actPrompt() && level === 'act') return 'not on yet';
    if (this.link() !== 'connected') return null;
    if (level === current.effective_level) return 'on';
    if (level === current.settings.level) return 'saved';
    return null;
  }

  protected consentHelp(mode: BrowserConsentMode): string {
    return CONSENT_MODES.find((m) => m.value === mode)?.description ?? '';
  }

  protected levelLabel(level: BrowserLevel): string {
    return LEVEL_LABELS[level];
  }

  protected trustedColumn(): boolean {
    return this.view()?.settings.level === 'act';
  }

  protected atSiteLimit(): boolean {
    return (this.view()?.settings.allowlist.length ?? 0) >= MAX_SITE_RULES;
  }

  protected siteRows(): { rule: BrowserSiteRule; removed: boolean }[] {
    const rows = (this.view()?.settings.allowlist ?? []).map((rule) => ({ rule, removed: false }));
    const removed = this.removed();
    if (removed) {
      rows.splice(Math.min(removed.index, rows.length), 0, { rule: removed.rule, removed: true });
    }
    const needle = this.filter().trim().toLowerCase();
    return needle ? rows.filter((row) => row.rule.site.toLowerCase().includes(needle)) : rows;
  }

  protected siteLetter(site: string): string {
    return this.siteHost(site).replace(/^\*\./, '').charAt(0);
  }

  protected siteHost(site: string): string {
    return site.slice(this.siteScheme(site).length);
  }

  protected siteScheme(site: string): string {
    return /^https?:\/\//.exec(site)?.[0] ?? '';
  }

  protected onFilter(event: Event): void {
    this.filter.set((event.target as HTMLInputElement).value);
  }

  protected onDraft(event: Event): void {
    this.draft.set((event.target as HTMLInputElement).value);
  }

  protected async addSite(): Promise<void> {
    const site = this.draft().trim();
    const current = this.view();
    if (!site || !current) return;
    this.clearRemoved();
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
    const index = current.settings.allowlist.findIndex((r) => r.site === rule.site);
    this.clearRemoved();
    const saved = await this.saveWith({
      allowlist: current.settings.allowlist.filter((r) => r.site !== rule.site),
    });
    if (!saved) return;
    this.removed.set({ rule, index });
    this.undoTimer = setTimeout(() => this.removed.set(null), UNDO_MS);
  }

  protected async undoRemove(): Promise<void> {
    const removed = this.removed();
    const current = this.view();
    if (!removed || !current) return;
    this.clearRemoved();
    const allowlist = [...current.settings.allowlist];
    allowlist.splice(Math.min(removed.index, allowlist.length), 0, removed.rule);
    await this.saveWith({ allowlist });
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

  protected async onTrusted(rule: BrowserSiteRule, event: Event): Promise<void> {
    const current = this.view();
    if (!current) return;
    const trusted = (event.target as HTMLInputElement).checked;
    if (trusted && this.trustedLocked(rule)) return;
    await this.saveWith({
      allowlist: current.settings.allowlist.map((r) =>
        r.site === rule.site ? { ...r, trusted } : r
      ),
    });
  }

  protected isWildcard(rule: BrowserSiteRule): boolean {
    return rule.site.startsWith('*.');
  }

  protected trustedLocked(rule: BrowserSiteRule): boolean {
    return !!rule.work_from_screenshots || !!this.view()?.locks.trusted_sites.includes(rule.site);
  }

  protected async onShowActions(event: Event): Promise<void> {
    await this.saveWith({ show_actions: (event.target as HTMLInputElement).checked });
  }

  protected onPageDraft(event: Event): void {
    this.pageDraft.set((event.target as HTMLInputElement).value);
  }

  protected async addPage(): Promise<void> {
    const page = this.pageDraft().trim();
    const current = this.view();
    if (!page || !current) return;
    const saved = await this.saveWith({
      sensitive_pages: [...current.settings.sensitive_pages, page],
    });
    if (saved) this.pageDraft.set('');
  }

  protected async removePage(page: string): Promise<void> {
    const current = this.view();
    if (!current) return;
    await this.saveWith({
      sensitive_pages: current.settings.sensitive_pages.filter((p) => p !== page),
    });
  }

  protected async onScreenshot(event: Event): Promise<void> {
    await this.saveWith({ screenshot: (event.target as HTMLInputElement).checked });
  }

  protected screensLock(): string | null {
    const current = this.view();
    let reason: string | null = null;
    if (
      current &&
      (!current.organization.work_from_screenshots || current.organization.max_level !== 'act')
    ) {
      reason = 'Turned off by your organization';
    } else if (current?.pii_policy_active) {
      reason = 'Off while the PII policy is on';
    } else if (current && current.read_only !== null) {
      reason = 'Off while read-only is on';
    }
    return reason;
  }

  protected screensSites(): string[] {
    return (this.view()?.settings.allowlist ?? [])
      .filter((rule) => rule.work_from_screenshots)
      .map((rule) => rule.site);
  }

  protected screensMissing(): readonly { id: ScreensCondition; text: string; fix: string }[] {
    const current = this.view();
    return current
      ? SCREENS_CONDITIONS.filter((condition) => !condition.met(current.settings))
      : [];
  }

  protected screensOn(): boolean {
    return (this.view()?.screenshot_sites.length ?? 0) > 0;
  }

  protected siteCount(count: number): string {
    return count === 1 ? '1 site' : `${count} sites`;
  }

  protected screensOptions(): { site: string; reason: string }[] {
    const current = this.view();
    const locked = current?.locks.work_from_screenshots ?? [];
    return (current?.settings.allowlist ?? [])
      .filter((rule) => !rule.work_from_screenshots)
      .map((rule) => ({
        site: rule.site,
        reason: locked.includes(rule.site)
          ? 'exact sites only'
          : rule.trusted
            ? 'acts without asking'
            : '',
      }));
  }

  protected screensTarget(): string {
    const pick = this.screensPick();
    return this.screensRequested() ?? (pick === OTHER_SITE ? this.screensOther().trim() : pick);
  }

  protected screensAdds(): boolean {
    const target = this.screensTarget();
    return target !== '' && this.listedSite(target) === null;
  }

  protected openScreens(): void {
    this.screensPick.set(this.screensOptions().length > 0 ? '' : OTHER_SITE);
    this.screensOther.set('');
    this.screensOpen.set(true);
  }

  protected closeScreens(): void {
    this.screensOpen.set(false);
    this.screensOther.set('');
    if (this.screensRequested() !== null) this.screensRequests.dismiss();
  }

  protected onScreensPick(event: Event): void {
    this.screensPick.set((event.target as HTMLSelectElement).value);
  }

  protected onScreensOther(event: Event): void {
    this.screensOther.set((event.target as HTMLInputElement).value);
  }

  protected async fixScreens(condition: ScreensCondition): Promise<void> {
    if (condition === 'level') {
      this.onLevel('act');
    } else {
      await this.saveWith({ [condition]: true });
    }
  }

  protected async turnScreensOn(): Promise<void> {
    const site = this.screensTarget();
    const current = this.view();
    if (!site || !current || this.screensMissing().length > 0) return;
    const listed = this.listedSite(site);
    const allowlist =
      listed !== null
        ? current.settings.allowlist.map((rule) =>
            rule.site === listed ? { ...rule, work_from_screenshots: true } : rule
          )
        : [
            ...current.settings.allowlist,
            { site, build_urls: false, trusted: false, work_from_screenshots: true },
          ];
    const saved = await this.saveWith({ allowlist });
    if (saved) this.closeScreens();
  }

  private listedSite(site: string): string | null {
    const origin = webOrigin(site);
    const rule = (this.view()?.settings.allowlist ?? []).find(
      (r) => r.site === site || r.site === origin
    );
    return rule?.site ?? null;
  }

  protected async turnScreensOff(site: string): Promise<void> {
    const current = this.view();
    if (!current) return;
    await this.saveWith({
      allowlist: current.settings.allowlist.map((rule) =>
        rule.site === site ? { ...rule, work_from_screenshots: false } : rule
      ),
    });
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

  private clearRemoved(): void {
    clearTimeout(this.undoTimer);
    this.removed.set(null);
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

function webOrigin(text: string): string {
  const url = URL.canParse(text) ? new URL(text) : null;
  const web =
    url !== null &&
    (url.protocol === 'https:' || url.protocol === 'http:') &&
    url.username === '' &&
    url.password === '';
  return web ? url.origin : text;
}

import {
  ChangeDetectionStrategy,
  Component,
  computed,
  effect,
  inject,
  input,
  output,
  signal,
  untracked,
} from '@angular/core';

import { TauriService } from '../../services/tauri.service';
import { getAccessSettings, setReadOnlyMode } from '../../services/tauri-commands.generated';
import { PendingChangesService } from '../../services/pending-changes.service';
import { ProjectAccessService } from '../../services/project-access.service';
import { FeatureFlagsService } from '../../services/feature-flags.service';
import { ToggleComponent } from '../../shared/toggle.component';
import { AccessSettingsView, READ_ONLY_SECTION_ID } from '../../models/access';
import { errorText } from '../../shared/error-text';

/** Project switch that makes every integration and plugin read-only. */
@Component({
  selector: 'app-access-section',
  imports: [ToggleComponent],
  changeDetection: ChangeDetectionStrategy.OnPush,
  host: { class: 'block' },
  template: `
    <section
      [id]="sectionId"
      class="border-t border-[var(--line)] pt-6"
      data-testid="settings-section-access"
    >
      <h2 class="view-title view-title-section text-[var(--ink)]">Read-only integrations</h2>
      <p
        class="mt-1 text-[12.5px] leading-relaxed text-[var(--ink-dim)]"
        data-testid="read-only-intro"
      >
        Read-only stops the agent from changing anything through Speedwave's integrations and
        plugins: it cannot send messages, edit issues or push code. It can still read from them.
        @if (browserFlag()) {
          <span data-testid="read-only-intro-browser"
            >In your browser it can read only the tabs you add yourself.</span
          >
        }
      </p>

      @let current = view();
      @if (current !== null) {
        <div class="mt-4 flex items-center justify-between gap-3">
          <div>
            <div class="text-[12px] text-[var(--ink)]">All integrations and plugins read-only</div>
            <div class="text-[11px] text-[var(--ink-mute)]" data-testid="read-only-summary">
              Applies to every integration, macOS integration and installed plugin.
            </div>
            @if (current.read_only_locked) {
              <div class="text-[11px] text-[var(--ink-mute)]" data-testid="read-only-locked-note">
                Set by your organization. It cannot be changed here.
              </div>
            }
          </div>
          <app-toggle
            testId="read-only-toggle"
            ariaLabel="All integrations and plugins read-only"
            [checked]="current.read_only"
            [disabled]="current.read_only_locked || busy()"
            (changed)="onToggle($event)"
          />
        </div>
      }

      <details
        class="mt-4 rounded border border-[var(--line)] bg-[var(--bg-1)] px-3 py-3"
        data-testid="read-only-details"
      >
        <summary class="cursor-pointer select-none text-[12px] text-[var(--ink-dim)]">
          What read-only blocks and allows
        </summary>
        <dl
          class="mt-3 space-y-2 text-[11.5px] leading-relaxed text-[var(--ink-dim)]"
          data-testid="read-only-help"
        >
          <div>
            <dt class="text-[var(--ink)]">Blocked</dt>
            <dd>
              Changes in every integration, macOS integration and installed plugin: no messages
              sent, no issues created or edited, nothing deleted, no git push.
            </dd>
          </div>
          <div>
            <dt class="text-[var(--ink)]">Still works</dt>
            <dd>
              Reading from them, and the agent's work in the project: it edits files, runs commands
              and saves downloads and documents into the project folder.
            </dd>
          </div>
          <div>
            <dt class="text-[var(--ink)]">Not covered</dt>
            <dd>
              Internet access from the container, credentials you put into the container by hand.
            </dd>
          </div>
          @if (browserFlag()) {
            <div data-testid="read-only-help-browser">
              <dt class="text-[var(--ink)]">Browser</dt>
              <dd>
                The agent reads the tabs you add to the Speedwave tab group. It cannot open pages,
                follow links, scroll, click or type.
              </dd>
            </div>
          }
          <div>
            <dt class="text-[var(--ink)]">One integration only</dt>
            <dd>Turn on Always read-only in its panel.</dd>
          </div>
        </dl>
        <p class="mt-3 text-[11px] text-[var(--ink-mute)]">
          Changing the switch restarts the containers of the project.
        </p>
      </details>
    </section>
  `,
})
export class AccessSectionComponent {
  readonly project = input<string | null>(null);
  readonly errorOccurred = output<string>();

  protected readonly sectionId = READ_ONLY_SECTION_ID;
  protected readonly view = signal<AccessSettingsView | null>(null);
  protected readonly busy = signal(false);
  protected readonly browserFlag = computed(() => this.flags.enabled('browser'));

  private readonly tauri = inject(TauriService);
  private readonly pendingChanges = inject(PendingChangesService);
  private readonly projectAccess = inject(ProjectAccessService);
  private readonly flags = inject(FeatureFlagsService);

  /** Reloads the view when the project changes. */
  constructor() {
    effect(() => {
      const project = this.project();
      untracked(() => {
        this.view.set(null);
        if (project) void this.load(project);
      });
    });
  }

  protected async onToggle(event: Event): Promise<void> {
    const enabled = (event.target as HTMLInputElement).checked;
    const project = this.project();
    if (!project) return;
    this.view.update((v) => v && { ...v, read_only: enabled });
    this.busy.set(true);
    try {
      const next = await setReadOnlyMode<AccessSettingsView>(this.tauri, {
        project,
        enabled,
      });
      this.projectAccess.record(project, next.read_only);
      if (this.project() === project) this.view.set(next);
      void this.pendingChanges.refresh(project);
    } catch (e: unknown) {
      this.errorOccurred.emit(errorText(e));
      await this.load(project);
    } finally {
      this.busy.set(false);
    }
  }

  private async load(project: string): Promise<void> {
    try {
      const next = await getAccessSettings<AccessSettingsView>(this.tauri, { project });
      if (this.project() === project && next) this.view.set(next);
    } catch (e: unknown) {
      this.errorOccurred.emit(errorText(e));
    }
  }
}

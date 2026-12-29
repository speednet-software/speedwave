import { ChangeDetectionStrategy, Component, computed, inject, input } from '@angular/core';
import { LoggerService } from '../../services/logger.service';
import { ProjectStateService } from '../../services/project-state.service';

/** General subsection of a project: its directory and whether it is the default project. */
@Component({
  selector: 'app-project-general',
  changeDetection: ChangeDetectionStrategy.OnPush,
  host: { class: 'block' },
  template: `
    <div class="rounded border border-[var(--line)]" data-testid="project-general">
      <div class="flex items-center gap-4 px-3.5 py-2.5">
        <div class="min-w-0 flex-1">
          <div class="text-[12.5px] font-medium text-[var(--ink)]">Directory</div>
          <div class="text-[11.5px] text-[var(--ink-mute)]">
            Folder mounted as /workspace for this project
          </div>
        </div>
        <span class="mono truncate text-[12px] text-[var(--ink-dim)]" data-testid="project-dir">{{
          dir()
        }}</span>
      </div>
      <div class="flex items-center gap-4 border-t border-[var(--line)] px-3.5 py-2.5">
        <div class="min-w-0 flex-1">
          <div class="text-[12.5px] font-medium text-[var(--ink)]">Default project</div>
          <div class="text-[11.5px] text-[var(--ink-mute)]">
            Opens when Speedwave starts; the CLI uses it without --project
          </div>
        </div>
        @if (isDefault()) {
          <span class="pill" data-testid="project-default-badge">default</span>
        } @else {
          <button
            type="button"
            class="mono rounded border border-[var(--line-strong)] px-2.5 py-0.5 text-[11px] text-[var(--ink)] hover:border-[var(--accent)]"
            data-testid="project-make-default"
            (click)="makeDefault()"
          >
            Make default
          </button>
        }
      </div>
    </div>
  `,
})
export class ProjectGeneralComponent {
  readonly project = input.required<string>();

  private readonly projectState = inject(ProjectStateService);
  private readonly logger = inject(LoggerService);

  protected readonly dir = computed(
    () => this.projectState.projects().find((entry) => entry.name === this.project())?.dir ?? ''
  );
  protected readonly isDefault = computed(
    () => this.projectState.defaultProject() === this.project()
  );

  protected async makeDefault(): Promise<void> {
    try {
      await this.projectState.makeDefault(this.project());
    } catch (err) {
      this.logger.error(`Failed to set the default project: ${String(err)}`);
    }
  }
}

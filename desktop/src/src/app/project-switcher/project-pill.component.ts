import { ChangeDetectionStrategy, Component, computed, inject } from '@angular/core';
import { ProjectStateService } from '../services/project-state.service';
import { UiStateService } from '../services/ui-state.service';
import { IconComponent } from '../shared/icon.component';
import { ProjectSquareComponent } from './project-square.component';

/** Header button of the views outside the chat: shows the project the view reads and opens the project menu. */
@Component({
  selector: 'app-project-pill',
  imports: [IconComponent, ProjectSquareComponent],
  changeDetection: ChangeDetectionStrategy.OnPush,
  host: { class: 'inline-flex' },
  template: `
    <button
      #pill
      type="button"
      data-testid="project-pill"
      class="mono flex items-center gap-1.5 text-[11px] text-[var(--ink)] hover:text-[var(--accent)]"
      title="Choose project"
      aria-label="Choose project"
      aria-haspopup="dialog"
      (click)="ui.toggleProjectSwitcher(pill.getBoundingClientRect().bottom)"
    >
      @if (projectName(); as name) {
        <app-project-square [name]="name" />
        <span>{{ name }}</span>
        @if (isDefault()) {
          <span class="pill" data-testid="project-pill-default">default</span>
        }
      } @else {
        <span>no project</span>
      }
      <app-icon name="chevron-down" class="h-3 w-3" />
    </button>
  `,
})
export class ProjectPillComponent {
  protected readonly ui = inject(UiStateService);
  private readonly projectState = inject(ProjectStateService);

  protected readonly projectName = computed(() => this.projectState.viewProject() ?? '');
  protected readonly isDefault = computed(
    () => this.projectName() !== '' && this.projectName() === this.projectState.defaultProject()
  );
}

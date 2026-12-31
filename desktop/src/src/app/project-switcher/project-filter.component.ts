import { ChangeDetectionStrategy, Component, inject, model } from '@angular/core';
import { ProjectStateService } from '../services/project-state.service';

/** Select that narrows a view to one project or to all projects. */
@Component({
  selector: 'app-project-filter',
  changeDetection: ChangeDetectionStrategy.OnPush,
  host: { class: 'inline-flex' },
  template: `
    <label class="mono flex items-center gap-2 text-[11px] text-[var(--ink-mute)]">
      <span>Project</span>
      <select
        class="mono rounded border border-[var(--line-strong)] bg-[var(--bg-2)] px-2 py-1 text-[11px] text-[var(--ink)] hover:bg-[var(--bg-3)] focus:outline-none focus:ring-1 focus:ring-[var(--accent)]"
        data-testid="project-filter"
        [attr.data-project]="selected()"
        aria-label="Filter by project"
        (change)="onChange($event)"
      >
        <option value="" [selected]="selected() === null">All projects</option>
        @for (entry of projectState.projects(); track entry.name) {
          <option [value]="entry.name" [selected]="selected() === entry.name">
            {{ entry.name }}
          </option>
        }
      </select>
    </label>
  `,
})
export class ProjectFilterComponent {
  readonly selected = model<string | null>(null);

  protected readonly projectState = inject(ProjectStateService);

  protected onChange(event: Event): void {
    const value = (event.target as HTMLSelectElement).value;
    this.selected.set(value === '' ? null : value);
  }
}

import { ChangeDetectionStrategy, Component, computed, effect, inject } from '@angular/core';
import { toSignal } from '@angular/core/rxjs-interop';
import { ActivatedRoute, Router } from '@angular/router';
import { ProjectStateService } from '../services/project-state.service';
import { ProjectListComponent } from './project-list/project-list.component';
import { ProjectSettingsComponent } from './project-settings/project-settings.component';
import { isProjectSection, type ProjectSection } from './project-sections';

/** Projects view: the project list and the settings of the selected project. */
@Component({
  selector: 'app-projects',
  imports: [ProjectListComponent, ProjectSettingsComponent],
  changeDetection: ChangeDetectionStrategy.OnPush,
  host: {
    class: 'flex h-full flex-col bg-[var(--bg)] text-[var(--ink)]',
  },
  template: `
    <div
      class="flex h-11 flex-shrink-0 items-center gap-3 border-b border-[var(--line)] bg-[var(--bg-1)] px-4 md:px-6"
    >
      <h1
        class="view-title view-title-page truncate text-[var(--ink)]"
        data-testid="projects-title"
      >
        Projects
      </h1>
    </div>
    <div class="flex min-h-0 flex-1">
      <app-project-list [selected]="project() ?? ''" (selectedChange)="select($event)" />
      @if (project(); as name) {
        <app-project-settings [project]="name" [section]="section()" [slug]="slug()" />
      } @else {
        <p
          class="mono flex-1 p-6 text-center text-[12px] text-[var(--ink-mute)]"
          data-testid="projects-empty"
        >
          No projects yet. Add one to get started.
        </p>
      }
    </div>
  `,
})
export class ProjectsComponent {
  private readonly route = inject(ActivatedRoute);
  private readonly router = inject(Router);
  private readonly projectState = inject(ProjectStateService);

  private readonly params = toSignal(this.route.paramMap, {
    initialValue: this.route.snapshot.paramMap,
  });
  private readonly requested = computed(() => this.params().get('project'));

  protected readonly project = computed(() => {
    const requested = this.requested();
    return requested !== null && this.isRegistered(requested)
      ? requested
      : this.projectState.defaultProject();
  });
  protected readonly slug = computed(() => this.params().get('slug'));
  protected readonly section = computed<ProjectSection>(() => {
    const section = this.slug() === null ? (this.params().get('section') ?? '') : 'plugins';
    return isProjectSection(section) ? section : 'general';
  });

  constructor() {
    effect(() => {
      const requested = this.requested();
      if (requested !== null && !this.isRegistered(requested)) {
        void this.router.navigate(['/projects']);
      }
    });
  }

  protected select(name: string): void {
    void this.router.navigate(['/projects', name, this.section()]);
  }

  private isRegistered(name: string): boolean {
    return this.projectState.projects().some((entry) => entry.name === name);
  }
}

import {
  ChangeDetectionStrategy,
  Component,
  computed,
  effect,
  inject,
  signal,
} from '@angular/core';
import { toSignal } from '@angular/core/rxjs-interop';
import { ActivatedRoute, Router } from '@angular/router';
import { ChatStateService } from '../services/chat-state.service';
import { ProjectStateService } from '../services/project-state.service';
import {
  CreateProjectModalComponent,
  type CreatedProject,
} from '../shared/create-project-modal/create-project-modal.component';
import { IconComponent } from '../shared/icon.component';
import { ProjectListComponent } from './project-list/project-list.component';
import { ProjectSettingsComponent } from './project-settings/project-settings.component';
import { SIGN_IN_PARAM, isProjectSection, type ProjectSection } from './project-sections';

/** Projects view: the project list, Add project and the settings of the selected project. */
@Component({
  selector: 'app-projects',
  imports: [
    CreateProjectModalComponent,
    IconComponent,
    ProjectListComponent,
    ProjectSettingsComponent,
  ],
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
      <button
        type="button"
        class="mono ml-auto flex flex-shrink-0 items-center gap-2 whitespace-nowrap rounded px-2 py-1.5 text-[11px] text-[var(--accent)] hover:bg-[var(--bg-2)]"
        data-testid="project-list-add"
        (click)="addOpen.set(true)"
      >
        <app-icon name="plus" class="h-3 w-3" />
        Add project
      </button>
    </div>
    @if (addNotice(); as notice) {
      <div
        class="mono flex-shrink-0 border-b border-[var(--line)] px-4 py-2 text-[11px] text-[var(--amber)] md:px-6"
        data-testid="projects-add-notice"
        role="status"
      >
        {{ notice }}
      </div>
    }
    <div class="flex min-h-0 flex-1">
      <app-project-list [selected]="project() ?? ''" (selectedChange)="select($event)" />
      @if (project(); as name) {
        <app-project-settings
          [project]="name"
          [section]="section()"
          [slug]="slug()"
          [signInTo]="signInTo()"
        />
      } @else {
        <p
          class="mono flex-1 p-6 text-center text-[12px] text-[var(--ink-mute)]"
          data-testid="projects-empty"
        >
          No projects yet. Add one to get started.
        </p>
      }
    </div>
    <app-create-project-modal
      [open]="addOpen()"
      [dismissible]="true"
      command="add_project"
      (created)="onAdded($event)"
      (closed)="addOpen.set(false)"
    />
  `,
})
export class ProjectsComponent {
  protected readonly addOpen = signal(false);
  protected readonly addNotice = signal('');

  private readonly route = inject(ActivatedRoute);
  private readonly router = inject(Router);
  private readonly projectState = inject(ProjectStateService);
  private readonly chat = inject(ChatStateService);

  private readonly params = toSignal(this.route.paramMap, {
    initialValue: this.route.snapshot.paramMap,
  });
  private readonly query = toSignal(this.route.queryParamMap, {
    initialValue: this.route.snapshot.queryParamMap,
  });
  private readonly requested = computed(() => this.params().get('project'));

  protected readonly project = computed(() => {
    const requested = this.requested();
    return requested !== null && this.isRegistered(requested)
      ? requested
      : this.projectState.defaultProject();
  });
  protected readonly slug = computed(() => this.params().get('slug'));
  protected readonly signInTo = computed(() => this.query().get(SIGN_IN_PARAM));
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

  protected async onAdded(created: CreatedProject): Promise<void> {
    this.addOpen.set(false);
    await this.projectState.reloadProjects();
    this.select(created.name);
    this.addNotice.set('');
    try {
      await this.chat.openTab(created.name);
    } catch (err) {
      this.addNotice.set(err instanceof Error ? err.message : String(err));
    }
  }

  private isRegistered(name: string): boolean {
    return this.projectState.projects().some((entry) => entry.name === name);
  }
}

import {
  ChangeDetectionStrategy,
  ChangeDetectorRef,
  Component,
  computed,
  effect,
  inject,
  signal,
} from '@angular/core';
import { LoggerService } from '../services/logger.service';
import { ChatStateService, MAX_CHAT_TABS } from '../services/chat-state.service';
import { ProjectStateService } from '../services/project-state.service';
import { UiStateService } from '../services/ui-state.service';
import type { ProjectEntry } from '../models/update';
import {
  CreateProjectModalComponent,
  type CreatedProject,
} from '../shared/create-project-modal/create-project-modal.component';
import { IconComponent } from '../shared/icon.component';
import { SpinIconComponent } from '../shared/spin-icon.component';
import { TooltipDirective } from '../shared/tooltip.directive';
import { ProjectSquareComponent } from './project-square.component';

/**
 * Project menu of the views outside the chat — toggled from the view pill / command palette; visibility is
 * wired to {@link UiStateService.projectSwitcherOpen}. `showAddForm` tracks the inline "Add project" form's own collapse state.
 */
@Component({
  selector: 'app-project-switcher',
  imports: [
    CreateProjectModalComponent,
    IconComponent,
    ProjectSquareComponent,
    SpinIconComponent,
    TooltipDirective,
  ],
  changeDetection: ChangeDetectionStrategy.OnPush,
  template: `
    @if (ui.projectSwitcherOpen()) {
      <!-- Click-outside backdrop — closes the dropdown. -->
      <div
        class="fixed inset-0 z-[1000]"
        data-testid="project-switcher-backdrop"
        aria-hidden="true"
        (click)="ui.closeProjectSwitcher()"
      ></div>
      <div
        class="fixed right-2 z-[1001] w-[calc(100vw-1rem)] max-w-xs sm:right-4 sm:w-72"
        [style.top.px]="ui.projectSwitcherTop()"
        data-testid="project-switcher-dropdown"
        role="dialog"
        aria-label="Switch project"
      >
        <div class="rounded border border-[var(--line-strong)] bg-[var(--bg-1)] shadow-2xl">
          <!-- Body: project rows -->
          <div class="max-h-64 overflow-y-auto p-1">
            @for (entry of visibleProjects(); track entry.project.name) {
              @let pendingDelete = entry.project.name === pendingDeleteName();
              @let removing = entry.project.name === removingName();
              @let rowDisabled = entry.isActive || removingName() !== null;
              <div
                class="group flex items-center gap-1 rounded px-2 py-1.5"
                [class]="entry.isActive ? rowActiveClasses : rowInactiveClasses"
              >
                @if (pendingDelete) {
                  <div
                    class="flex min-w-0 flex-1 items-center justify-between gap-2"
                    [attr.data-testid]="'project-switcher-confirm-' + entry.project.name"
                    role="alertdialog"
                    aria-label="Confirm remove project"
                  >
                    <span class="mono truncate text-[11.5px] text-[var(--ink-dim)]"
                      >Sure?
                      @if (openTabCount(entry.project.name); as tabs) {
                        <span
                          [attr.data-testid]="'project-switcher-confirm-tabs-' + entry.project.name"
                        >
                          {{ tabs }} open {{ tabs === 1 ? 'tab' : 'tabs' }} will close.</span
                        >
                      }
                    </span>
                    <div class="flex shrink-0 items-center gap-1">
                      <button
                        type="button"
                        class="mono rounded border border-red-500/40 px-2 py-0.5 text-[11px] text-red-300 hover:bg-red-500/10"
                        [attr.data-testid]="'project-switcher-confirm-yes-' + entry.project.name"
                        (click)="confirmRemove(entry.project.name)"
                      >
                        delete
                      </button>
                      <button
                        type="button"
                        class="mono rounded border border-[var(--line)] px-2 py-0.5 text-[11px] text-[var(--ink-mute)] hover:text-[var(--ink)]"
                        [attr.data-testid]="'project-switcher-confirm-no-' + entry.project.name"
                        (click)="cancelRemove()"
                      >
                        cancel
                      </button>
                    </div>
                  </div>
                } @else {
                  <button
                    type="button"
                    class="flex min-w-0 flex-1 items-center gap-2 text-left"
                    [class.cursor-default]="rowDisabled"
                    [attr.data-testid]="'project-switcher-item-' + entry.project.name"
                    [disabled]="rowDisabled"
                    [attr.aria-current]="entry.isActive ? 'true' : null"
                    (click)="viewProject(entry.project.name)"
                  >
                    <app-project-square [name]="entry.project.name" />
                    <span
                      class="mono truncate text-[12px]"
                      [class]="entry.isActive ? 'text-[var(--ink-mute)]' : 'text-[var(--ink-dim)]'"
                      >{{ entry.project.name }}</span
                    >
                    @if (entry.isActive) {
                      <span class="sr-only">current project</span>
                    }
                    @if (entry.isDefault) {
                      <span
                        class="pill flex-shrink-0"
                        [attr.data-testid]="'project-switcher-default-' + entry.project.name"
                        >default</span
                      >
                    }
                  </button>
                  @if (!entry.isDefault && removingName() === null) {
                    <button
                      type="button"
                      class="mono flex shrink-0 items-center px-1 text-[10px] text-[var(--ink-mute)] opacity-0 hover:text-[var(--ink)] focus:opacity-100 group-hover:opacity-100 group-focus-within:opacity-100"
                      [attr.data-testid]="'project-switcher-make-default-' + entry.project.name"
                      [attr.aria-label]="'Make ' + entry.project.name + ' the default project'"
                      (click)="makeDefault(entry.project.name)"
                    >
                      make default
                    </button>
                  }
                  @if (removing) {
                    <span
                      class="mono inline-flex shrink-0 items-center gap-1 px-1 text-[10px] text-[var(--ink-mute)]"
                      [attr.data-testid]="'project-switcher-removing-' + entry.project.name"
                      role="status"
                    >
                      <app-spin-icon />
                      removing...
                    </span>
                  } @else if (!entry.isActive && removingName() === null) {
                    <button
                      type="button"
                      class="flex shrink-0 items-center px-1 text-[var(--ink-mute)] opacity-0 hover:text-red-300 focus:opacity-100 group-hover:opacity-100 group-focus-within:opacity-100"
                      [attr.data-testid]="'project-switcher-remove-' + entry.project.name"
                      [attr.aria-label]="'Remove project ' + entry.project.name"
                      appTooltip="Remove from list?"
                      placement="top"
                      (click)="requestRemove(entry.project.name)"
                    >
                      <app-icon name="trash" class="h-3.5 w-3.5" />
                    </button>
                  }
                  <span
                    class="mono flex h-3.5 w-3.5 flex-shrink-0 cursor-default select-none items-center justify-center rounded-full border border-[var(--line-strong)] text-[9px] text-[var(--ink-mute)]"
                    [appTooltip]="entry.project.dir"
                    placement="top"
                    [attr.aria-label]="'Project directory: ' + entry.project.dir"
                    [attr.data-testid]="'project-switcher-item-info-' + entry.project.name"
                    tabindex="0"
                    >i</span
                  >
                }
              </div>
              @if (removeError()?.project === entry.project.name) {
                <div
                  class="mono px-2 pb-1.5 text-[10px] text-red-300"
                  [attr.data-testid]="'project-switcher-remove-error-' + entry.project.name"
                  role="alert"
                >
                  {{ removeError()?.msg }}
                </div>
              }
            } @empty {
              <div
                class="mono px-2 py-2 text-[11px] text-[var(--ink-mute)]"
                data-testid="project-switcher-empty"
              >
                no projects
              </div>
            }
          </div>

          @if (addNotice(); as notice) {
            <div
              class="mono border-t border-[var(--line)] px-3 py-2 text-[11px] text-[var(--amber)]"
              data-testid="project-switcher-add-notice"
              role="status"
            >
              {{ notice }}
            </div>
          }

          <!-- Footer: opens the shared create-project modal -->
          <div class="border-t border-[var(--line)] p-1">
            <button
              type="button"
              class="mono flex w-full items-center gap-2 rounded px-2 py-1.5 text-left text-[11px] text-[var(--accent)] hover:bg-[var(--bg-2)]"
              data-testid="add-project-btn"
              (click)="openAddForm()"
            >
              + add project...
            </button>
          </div>
        </div>
      </div>
    }

    <app-create-project-modal
      [open]="showAddForm()"
      [dismissible]="true"
      command="add_project"
      (created)="onProjectAdded($event)"
      (closed)="closeAddForm()"
    />
  `,
})
export class ProjectSwitcherComponent {
  /** Message shown in the dropdown after a project was added and no tab could open for it. */
  readonly addNotice = signal<string>('');

  /** Whether the shared create-project modal is currently visible. */
  readonly showAddForm = signal<boolean>(false);

  /** Name of the row pending remove confirmation; `null` when none. */
  readonly pendingDeleteName = signal<string | null>(null);

  /** Backend error to surface inline under a row; `null` when none. */
  readonly removeError = signal<{ msg: string; project: string } | null>(null);

  /** Row whose backend removal is in flight; one removal at a time, `null` when idle. */
  readonly removingName = signal<string | null>(null);

  /** Tailwind class string for the active row (highlighted bg, no hover-bg). */
  readonly rowActiveClasses = 'bg-[var(--bg-2)]';
  /** Tailwind class string for inactive rows — relies on `.hover-bg` utility. */
  readonly rowInactiveClasses = 'hover-bg';

  /** UI state service — exposed to the template for the visibility binding. */
  readonly ui = inject(UiStateService);
  /** Current projects + filter, decorated with swatch + shortcut + active flag. */
  readonly visibleProjects = computed(() => this.projectsWithMeta());

  private cdr = inject(ChangeDetectorRef);
  private projectState = inject(ProjectStateService);
  private chat = inject(ChatStateService);
  private logger = inject(LoggerService);
  private readonly projects = this.projectState.projects;

  /** Registers reactive cleanup of transient pending/error state. */
  constructor() {
    effect(() => {
      if (!this.ui.projectSwitcherOpen()) {
        this.pendingDeleteName.set(null);
        this.removeError.set(null);
      }
    });
    effect(() => {
      const names = new Set(this.projects().map((p) => p.name));
      const pending = this.pendingDeleteName();
      if (pending !== null && !names.has(pending)) {
        this.pendingDeleteName.set(null);
      }
      const err = this.removeError();
      if (err !== null && !names.has(err.project)) {
        this.removeError.set(null);
      }
    });
  }

  /**
   * Shows a project in the views outside the chat and closes the dropdown; no tab and no default project changes.
   * @param name - The name of the project to show.
   */
  viewProject(name: string): void {
    this.ui.closeProjectSwitcher();
    this.showAddForm.set(false);
    this.projectState.setViewProject(name);
    this.cdr.markForCheck();
  }

  /**
   * Marks a project as the default one.
   * @param name - The name of the project to make the default.
   */
  async makeDefault(name: string): Promise<void> {
    try {
      await this.projectState.makeDefault(name);
    } catch (err) {
      this.logger.error(`Failed to set the default project: ${String(err)}`);
    }
    this.cdr.markForCheck();
  }

  /**
   * Number of open chat tabs of a project.
   * @param name - The project name.
   */
  openTabCount(name: string): number {
    return Array.from(this.chat.tabs().values()).filter((store) => store.project === name).length;
  }

  /**
   * Resumes UI flow once the create-project modal has registered a new project: opens a tab in it.
   * @param created - The project that was registered.
   */
  async onProjectAdded(created: CreatedProject): Promise<void> {
    this.showAddForm.set(false);
    this.ui.closeProjectSwitcher();
    await this.projectState.reloadProjects();
    if (this.chat.canOpenTab()) {
      this.addNotice.set('');
      await this.chat.openTab(created.name);
    } else {
      this.addNotice.set(`Maximum ${MAX_CHAT_TABS} tabs. Close a tab to open another.`);
      this.ui.toggleProjectSwitcher();
    }
    this.cdr.markForCheck();
  }

  /** Closes the create-project modal without registering a new project. */
  closeAddForm(): void {
    this.showAddForm.set(false);
    this.cdr.markForCheck();
  }

  /** Opens the shared create-project modal from the dropdown footer. */
  openAddForm(): void {
    this.addNotice.set('');
    this.ui.closeProjectSwitcher();
    this.showAddForm.set(true);
    this.cdr.markForCheck();
  }

  /**
   * Swaps the row into the confirm prompt.
   * @param name - The project to mark as pending removal.
   */
  requestRemove(name: string): void {
    if (this.removingName() !== null) {
      return;
    }
    this.pendingDeleteName.set(name);
    this.removeError.set(null);
    this.cdr.markForCheck();
  }

  /** Dismisses the confirm prompt without removing. */
  cancelRemove(): void {
    this.pendingDeleteName.set(null);
    this.cdr.markForCheck();
  }

  /**
   * Confirms removal and calls the backend.
   * @param name - The project to remove.
   */
  async confirmRemove(name: string): Promise<void> {
    if (this.removingName() !== null) {
      return;
    }
    this.pendingDeleteName.set(null);
    this.removingName.set(name);
    try {
      await this.projectState.removeProject(name);
      this.removeError.set(null);
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      this.removeError.set({ msg, project: name });
      this.logger.error(`Failed to remove project: ${msg}`);
    } finally {
      this.removingName.set(null);
    }
    this.cdr.markForCheck();
  }

  private projectsWithMeta(): ReadonlyArray<{
    project: ProjectEntry;
    isActive: boolean;
    isDefault: boolean;
  }> {
    const viewed = this.projectState.viewProject();
    const defaultProject = this.projectState.defaultProject();
    return this.projects().map((project) => ({
      project,
      isActive: project.name === viewed,
      isDefault: project.name === defaultProject,
    }));
  }
}

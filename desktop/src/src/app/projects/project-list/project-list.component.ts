import {
  ChangeDetectionStrategy,
  Component,
  computed,
  inject,
  input,
  output,
  signal,
} from '@angular/core';
import {
  CdkDrag,
  CdkDragHandle,
  CdkDropList,
  moveItemInArray,
  type CdkDragDrop,
} from '@angular/cdk/drag-drop';
import { ChatStateService } from '../../services/chat-state.service';
import { LoggerService } from '../../services/logger.service';
import { ProjectStateService } from '../../services/project-state.service';
import type { ProjectEntry } from '../../models/update';
import {
  CreateProjectModalComponent,
  type CreatedProject,
} from '../../shared/create-project-modal/create-project-modal.component';
import { IconComponent } from '../../shared/icon.component';
import { SpinIconComponent } from '../../shared/spin-icon.component';
import { ProjectSquareComponent } from '../../project-switcher/project-square.component';

/** Ordered list of the registered projects with default, reorder, add and remove. */
@Component({
  selector: 'app-project-list',
  imports: [
    CdkDrag,
    CdkDragHandle,
    CdkDropList,
    CreateProjectModalComponent,
    IconComponent,
    ProjectSquareComponent,
    SpinIconComponent,
  ],
  changeDetection: ChangeDetectionStrategy.OnPush,
  host: {
    class: 'flex min-h-0 w-60 flex-none flex-col border-r border-[var(--line)] bg-[var(--bg-1)]',
  },
  styles: `
    .cdk-drag-placeholder {
      opacity: 0.3;
    }
    .cdk-drag-animating,
    .cdk-drop-list-dragging .cdk-drag:not(.cdk-drag-placeholder) {
      transition: transform 150ms cubic-bezier(0, 0, 0.2, 1);
    }
  `,
  template: `
    <div
      class="mono flex items-center justify-between px-3.5 pb-2 pt-3 text-[10px] font-medium uppercase tracking-widest text-[var(--ink-mute)]"
    >
      <span>Projects</span>
      <span data-testid="project-list-count">{{ projects().length }}</span>
    </div>

    <nav
      class="min-h-0 flex-1 overflow-y-auto px-1.5"
      aria-label="Projects"
      data-testid="project-list"
      cdkDropList
      (cdkDropListDropped)="drop($event)"
    >
      @for (project of projects(); track project.name) {
        @if (pendingRemoval() === project.name) {
          <div
            class="my-0.5 rounded border border-red-500/35 bg-red-500/[0.06] px-2.5 py-2 text-[11.5px] text-[var(--ink-dim)]"
            role="alertdialog"
            aria-label="Confirm remove project"
            [attr.data-testid]="'project-list-confirm-' + project.name"
            cdkDrag
            [cdkDragDisabled]="true"
          >
            <p [attr.data-testid]="'project-list-confirm-text-' + project.name">
              {{ removalMessage(project) }}
            </p>
            <div class="mt-2 flex gap-2">
              <button
                type="button"
                class="mono rounded border border-red-500/40 px-2 py-0.5 text-[11px] text-red-300 hover:bg-red-500/10"
                [attr.data-testid]="'project-list-confirm-yes-' + project.name"
                (click)="confirmRemoval(project.name)"
              >
                Remove
              </button>
              <button
                type="button"
                class="mono rounded border border-[var(--line)] px-2 py-0.5 text-[11px] text-[var(--ink-mute)] hover:text-[var(--ink)]"
                [attr.data-testid]="'project-list-confirm-no-' + project.name"
                (click)="cancelRemoval()"
              >
                Cancel
              </button>
            </div>
          </div>
        } @else {
          <div
            class="group flex items-center gap-1.5 rounded border py-1.5 pl-0.5 pr-1"
            [class]="
              project.name === selected()
                ? 'border-[var(--line-strong)] bg-[var(--bg-3)] text-[var(--ink)]'
                : 'hover-bg border-transparent text-[var(--ink-dim)]'
            "
            [attr.data-testid]="'project-list-item-' + project.name"
            cdkDrag
            [cdkDragData]="project.name"
            [cdkDragDisabled]="busy()"
          >
            <span
              cdkDragHandle
              class="grid w-3.5 cursor-grab place-items-center text-[var(--ink-mute)] opacity-0 group-hover:opacity-100 group-focus-within:opacity-100"
              [attr.data-testid]="'project-list-grip-' + project.name"
              title="Drag to reorder"
            >
              <app-icon name="grip" class="h-3 w-3" />
            </span>
            <button
              type="button"
              class="flex min-w-0 flex-1 items-center gap-2 text-left"
              [attr.data-testid]="'project-list-select-' + project.name"
              [attr.aria-current]="project.name === selected() ? 'true' : null"
              (click)="selectedChange.emit(project.name)"
            >
              <app-project-square [name]="project.name" />
              <span class="min-w-0">
                <span class="mono block truncate text-[12px] leading-tight">{{
                  project.name
                }}</span>
                <span
                  class="mono block text-[10px] leading-tight text-[var(--ink-mute)]"
                  [attr.data-testid]="'project-list-tabs-' + project.name"
                  >{{ tabsLabel(project.name) }}</span
                >
              </span>
            </button>
            @if (project.name === defaultProject()) {
              <span
                class="flex-none p-0.5 text-[var(--amber)]"
                role="img"
                aria-label="Default project"
                title="Default project"
                [attr.data-testid]="'project-list-default-' + project.name"
              >
                <app-icon name="star-filled" class="h-3 w-3" />
              </span>
            } @else {
              <button
                type="button"
                class="flex-none p-0.5 text-[var(--ink-mute)] opacity-0 hover:text-[var(--ink)] focus:opacity-100 group-hover:opacity-100"
                title="Make default"
                [attr.aria-label]="'Make ' + project.name + ' the default project'"
                [attr.data-testid]="'project-list-make-default-' + project.name"
                (click)="makeDefault(project.name)"
              >
                <app-icon name="star" class="h-3 w-3" />
              </button>
            }
            @if (removing() === project.name) {
              <span
                class="mono inline-flex flex-none items-center gap-1 text-[10px] text-[var(--ink-mute)]"
                role="status"
                [attr.data-testid]="'project-list-removing-' + project.name"
              >
                <app-spin-icon />
              </span>
            } @else {
              <button
                type="button"
                class="flex-none p-0.5 text-[var(--ink-mute)] opacity-0 hover:text-red-300 focus:opacity-100 group-hover:opacity-100"
                [title]="'Remove ' + project.name"
                [attr.aria-label]="'Remove ' + project.name"
                [attr.data-testid]="'project-list-remove-' + project.name"
                [disabled]="busy()"
                (click)="requestRemoval(project.name)"
              >
                <app-icon name="trash" class="h-3 w-3" />
              </button>
            }
          </div>
          @if (error()?.project === project.name) {
            <div
              class="mono px-2 pb-1.5 text-[10px] text-red-300"
              role="alert"
              [attr.data-testid]="'project-list-error-' + project.name"
            >
              {{ error()?.message }}
            </div>
          }
        }
      }
    </nav>

    @if (listError()) {
      <div
        class="mono border-t border-[var(--line)] px-3 py-1.5 text-[10px] text-red-300"
        role="alert"
        data-testid="project-list-error"
      >
        {{ listError() }}
      </div>
    }

    <div class="border-t border-[var(--line)] p-2">
      <button
        type="button"
        class="mono flex w-full items-center gap-2 rounded px-2 py-1.5 text-left text-[11px] text-[var(--accent)] hover:bg-[var(--bg-2)]"
        data-testid="project-list-add"
        (click)="addOpen.set(true)"
      >
        <app-icon name="plus" class="h-3 w-3" />
        Add project
      </button>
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
export class ProjectListComponent {
  readonly selected = input.required<string>();
  readonly selectedChange = output<string>();

  protected readonly addOpen = signal(false);
  protected readonly pendingRemoval = signal<string | null>(null);
  protected readonly removing = signal<string | null>(null);
  protected readonly error = signal<{ project: string; message: string } | null>(null);
  protected readonly listError = signal('');

  private readonly projectState = inject(ProjectStateService);
  private readonly chat = inject(ChatStateService);
  private readonly logger = inject(LoggerService);

  protected readonly projects = this.projectState.projects;
  protected readonly defaultProject = this.projectState.defaultProject;
  protected readonly busy = computed(() => this.removing() !== null);

  protected tabsLabel(project: string): string {
    const count = this.chat.tabCounts().get(project) ?? 0;
    return count === 0 ? 'no tabs' : `${count} ${count === 1 ? 'tab' : 'tabs'}`;
  }

  protected removalMessage(project: ProjectEntry): string {
    const tabs = this.chat.tabCounts().get(project.name) ?? 0;
    const next = this.projects().find((entry) => entry.name !== project.name);
    const parts = [
      `Remove ${project.name} from Speedwave?`,
      closingSentence(tabs),
      `Files in ${project.dir} stay on disk.`,
    ];
    if (project.name === this.defaultProject() && next) {
      parts.push(`${next.name} becomes the default project.`);
    }
    return parts.join(' ');
  }

  protected drop(event: CdkDragDrop<unknown, unknown, string>): void {
    if (event.previousIndex !== event.currentIndex) {
      const names = this.projects().map((entry) => entry.name);
      moveItemInArray(names, event.previousIndex, event.currentIndex);
      void this.run(() => this.projectState.reorder(names), 'reorder the projects');
    }
  }

  protected makeDefault(name: string): void {
    void this.run(() => this.projectState.makeDefault(name), 'set the default project');
  }

  protected requestRemoval(name: string): void {
    this.error.set(null);
    this.pendingRemoval.set(name);
  }

  protected cancelRemoval(): void {
    this.pendingRemoval.set(null);
  }

  protected async confirmRemoval(name: string): Promise<void> {
    this.pendingRemoval.set(null);
    this.removing.set(name);
    try {
      await this.projectState.removeProject(name);
    } catch (err) {
      const message = err instanceof Error ? err.message : String(err);
      this.error.set({ project: name, message });
      this.logger.error(`Failed to remove project: ${message}`);
    } finally {
      this.removing.set(null);
    }
  }

  protected async onAdded(created: CreatedProject): Promise<void> {
    this.addOpen.set(false);
    await this.projectState.reloadProjects();
    this.selectedChange.emit(created.name);
  }

  private async run(action: () => Promise<void>, what: string): Promise<void> {
    this.listError.set('');
    try {
      await action();
    } catch (err) {
      this.listError.set(`Could not ${what}: ${err instanceof Error ? err.message : String(err)}`);
      this.logger.error(`Failed to ${what}: ${String(err)}`);
    }
  }
}

function closingSentence(tabs: number): string {
  let sentence = 'Its containers stop.';
  if (tabs === 1) {
    sentence = 'Its 1 chat tab closes and its containers stop.';
  } else if (tabs > 1) {
    sentence = `Its ${tabs} chat tabs close and its containers stop.`;
  }
  return sentence;
}

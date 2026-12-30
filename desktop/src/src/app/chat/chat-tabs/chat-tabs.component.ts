import { CdkDrag, CdkDropList, type CdkDragDrop } from '@angular/cdk/drag-drop';
import {
  ChangeDetectionStrategy,
  Component,
  ElementRef,
  afterRenderEffect,
  computed,
  effect,
  inject,
  signal,
  untracked,
  viewChild,
  type Signal,
} from '@angular/core';
import { ProjectSquareComponent } from '../../project-switcher/project-square.component';
import { CHAT_TAB_LIMIT_NOTICE, ChatStateService } from '../../services/chat-state.service';
import { ProjectAccessService } from '../../services/project-access.service';
import { ProjectStateService } from '../../services/project-state.service';
import { UiStateService } from '../../services/ui-state.service';
import { IconComponent } from '../../shared/icon.component';
import { ChatTabLabelComponent } from './chat-tab-label.component';
import { chatTabRow, type ChatTabRow } from './chat-tab-row';

/**
 * Browser-style tab bar for parallel chat sessions, inline in the chat header; overflowing tabs
 * scroll sideways past the pinned plus button. The header decides whether the strip is shown.
 */
@Component({
  selector: 'app-chat-tabs',
  imports: [CdkDrag, CdkDropList, IconComponent, ChatTabLabelComponent, ProjectSquareComponent],
  changeDetection: ChangeDetectionStrategy.OnPush,
  host: { class: 'flex h-full min-w-0 flex-1 items-stretch', 'data-testid': 'chat-tabs' },
  styles: `
    .tab-strip {
      scrollbar-width: none;
    }
    .tab-strip::-webkit-scrollbar {
      display: none;
    }
    .cdk-drag-placeholder {
      opacity: 0;
    }
    .cdk-drag-animating,
    .cdk-drop-list-dragging .cdk-drag:not(.cdk-drag-placeholder) {
      transition: transform 150ms cubic-bezier(0, 0, 0.2, 1);
    }
  `,
  template: `
    <div
      #strip
      class="tab-strip flex min-w-0 overflow-x-auto"
      role="tablist"
      aria-label="Chat tabs"
      data-testid="chat-tabs-strip"
      (wheel)="scrollStrip($event)"
      cdkDropList
      cdkDropListOrientation="horizontal"
      cdkDropListLockAxis="x"
      (cdkDropListDropped)="drop($event)"
    >
      @for (row of tabRows(); track row.id) {
        <div
          class="group flex min-w-[110px] max-w-[200px] flex-1 items-stretch border-r border-[var(--line)]"
          [class]="row.active ? 'bg-[var(--bg-3)]' : 'hover-bg'"
          role="presentation"
          data-testid="chat-tab"
          [attr.data-active]="row.active ? 'true' : null"
          [attr.data-title]="row.fullTitle"
          cdkDrag
          [cdkDragData]="row.id"
          cdkDragPreviewContainer="parent"
          cdkDragPreviewClass="bg-[var(--bg-3)]"
          (click)="chat.activateTab(row.id)"
        >
          <button
            type="button"
            class="flex min-w-0 flex-1 items-center px-3 text-left"
            role="tab"
            data-testid="chat-tab-activate"
            [attr.aria-selected]="row.active ? 'true' : 'false'"
            [attr.aria-label]="row.ariaLabel"
            [attr.title]="row.tooltip"
          >
            <app-chat-tab-label [row]="row" [emphasized]="row.active" />
          </button>
          <button
            type="button"
            class="flex flex-shrink-0 items-center px-2 text-[var(--ink-mute)] opacity-0 hover:text-[var(--ink)] group-hover:opacity-100"
            [class.opacity-100]="row.active"
            data-testid="chat-tab-close"
            [attr.aria-label]="'Close tab: ' + row.title"
            (click)="close($event, row.id)"
          >
            <app-icon name="x" class="h-3 w-3" />
          </button>
        </div>
      }
    </div>

    <button
      type="button"
      class="flex flex-shrink-0 items-center justify-center pl-3 pr-2 text-[var(--ink-mute)] hover:text-[var(--ink)] disabled:cursor-not-allowed disabled:opacity-40"
      [disabled]="chat.newTabBlockedReason() !== ''"
      [attr.title]="chat.newTabBlockedReason() || newTabLabel() + ' (⌘N)'"
      data-testid="chat-tabs-new"
      [attr.aria-label]="newTabLabel()"
      (click)="chat.openTabInCurrentProject()"
    >
      <app-icon name="plus" class="h-4 w-4" />
    </button>
    <button
      #menuButton
      type="button"
      class="flex flex-shrink-0 items-center justify-center border-l border-[var(--line)] px-1.5 text-[var(--ink-mute)] hover:text-[var(--ink)] disabled:cursor-not-allowed disabled:opacity-40"
      [disabled]="!chat.canOpenTab()"
      [attr.title]="chat.canOpenTab() ? 'New tab in another project (⌘⇧N)' : maxTabsTooltip"
      data-testid="chat-tabs-new-menu"
      aria-label="Choose project for new tab"
      aria-haspopup="menu"
      [attr.aria-expanded]="menuOpen()"
      (click)="toggleMenu()"
    >
      <app-icon name="chevron-down" class="h-3 w-3" />
    </button>

    @if (menuOpen()) {
      <div
        class="fixed inset-0 z-40"
        data-testid="chat-tabs-menu-backdrop"
        role="presentation"
        tabindex="-1"
        (click)="closeMenu()"
        (keydown.escape)="closeMenu()"
      ></div>
      <div
        class="fixed z-50 w-[280px] rounded border border-[var(--line)] bg-[var(--bg-1)] p-1 shadow-lg"
        role="menu"
        aria-label="New tab in project"
        data-testid="chat-tabs-menu"
        tabindex="-1"
        [style.top.px]="menuTop()"
        [style.left.px]="menuLeft()"
        (keydown.escape)="closeMenu()"
      >
        <div
          class="px-2 pb-1 pt-1.5 font-mono text-[10px] uppercase tracking-wider text-[var(--ink-mute)]"
        >
          New tab in project
        </div>
        @for (project of projectNames(); track project.name) {
          <button
            type="button"
            role="menuitem"
            class="hover-bg flex w-full items-center gap-2 rounded px-2 py-1.5 text-left text-[12px] text-[var(--ink-dim)]"
            data-testid="chat-tabs-menu-item"
            [attr.data-project]="project.name"
            [attr.data-default]="project.isDefault ? 'true' : null"
            (click)="openIn(project.name)"
          >
            <app-project-square [name]="project.name" />
            <span class="min-w-0 flex-1 truncate font-mono">{{ project.name }}</span>
            @if (project.isDefault) {
              <span class="pill flex-shrink-0" data-testid="chat-tabs-menu-default">default</span>
            }
          </button>
        }
      </div>
    }
  `,
})
export class ChatTabsComponent {
  protected readonly chat = inject(ChatStateService);
  protected readonly maxTabsTooltip = CHAT_TAB_LIMIT_NOTICE;
  private readonly projectState = inject(ProjectStateService);
  private readonly access = inject(ProjectAccessService);
  private readonly ui = inject(UiStateService);
  private readonly menuButton = viewChild.required<ElementRef<HTMLElement>>('menuButton');
  private seenMenuRequests = this.ui.newTabMenuRequested();
  private readonly readOnlyRequested = new Set<string>();

  protected readonly menuOpen = signal(false);
  protected readonly menuTop = signal(0);
  protected readonly menuLeft = signal(0);
  protected readonly currentProject = this.chat.activeTabProject;
  protected readonly newTabLabel = computed(() => {
    const project = this.currentProject() ?? this.projectState.defaultProject();
    return project === null ? 'New tab' : `New tab in ${project}`;
  });
  protected readonly projectNames = computed(() => {
    const defaultProject = this.projectState.defaultProject();
    return this.projectState
      .projects()
      .map((entry) => ({ name: entry.name, isDefault: entry.name === defaultProject }));
  });
  private readonly strip = viewChild.required<ElementRef<HTMLElement>>('strip');
  private readonly revealKey = computed(
    () => `${this.chat.activeTabId()}:${this.chat.tabs().size}`
  );

  constructor() {
    afterRenderEffect(() => {
      this.revealKey();
      this.revealActiveTab();
    });
    effect(() => {
      const requests = this.ui.newTabMenuRequested();
      if (requests === this.seenMenuRequests) return;
      this.seenMenuRequests = requests;
      untracked(() => {
        if (this.chat.canOpenTab()) this.openMenu();
      });
    });
    effect(() => {
      for (const store of this.chat.tabs().values()) {
        if (this.readOnlyRequested.has(store.project)) continue;
        this.readOnlyRequested.add(store.project);
        untracked(() => void this.access.refresh(store.project));
      }
    });
  }

  protected readonly tabRows: Signal<readonly ChatTabRow[]> = computed(() => {
    const activeId = this.chat.activeTabId();
    return Array.from(this.chat.tabs().entries(), ([id, store]) =>
      chatTabRow(id, store, id === activeId, this.access.isReadOnly(store.project))
    );
  });

  protected toggleMenu(): void {
    if (this.menuOpen()) this.closeMenu();
    else this.openMenu();
  }

  protected openIn(project: string): void {
    this.closeMenu();
    if (this.chat.canOpenTab()) void this.chat.openTab(project);
  }

  protected closeMenu(): void {
    this.menuOpen.set(false);
  }

  private openMenu(): void {
    const rect = this.menuButton().nativeElement.getBoundingClientRect();
    this.menuTop.set(rect.bottom + 4);
    this.menuLeft.set(Math.max(8, rect.right - 280));
    this.menuOpen.set(true);
  }

  protected close(event: Event, id: string): void {
    event.stopPropagation();
    void this.chat.requestCloseTab(id);
  }

  /**
   * Scrolls the strip sideways on a vertical mouse wheel, so a mouse without a horizontal wheel
   * reaches the tabs past the edge; horizontal (trackpad) scrolling and a strip that fits pass.
   * @param event - The strip's wheel event.
   */
  protected scrollStrip(event: WheelEvent): void {
    const strip = this.strip().nativeElement;
    if (strip.scrollWidth <= strip.clientWidth) return;
    if (Math.abs(event.deltaY) <= Math.abs(event.deltaX)) return;
    event.preventDefault();
    strip.scrollLeft += event.deltaY;
  }

  private revealActiveTab(): void {
    const strip = this.strip().nativeElement;
    const tab = strip.querySelector<HTMLElement>('[data-testid="chat-tab"][data-active="true"]');
    if (!tab) return;
    const view = strip.getBoundingClientRect();
    const rect = tab.getBoundingClientRect();
    if (rect.left < view.left) {
      strip.scrollLeft -= view.left - rect.left;
    } else if (rect.right > view.right) {
      strip.scrollLeft += rect.right - view.right;
    }
  }

  /**
   * Moves the dragged tab to the slot it was dropped on.
   * @param event - The drop list's drop event, carrying the dragged tab's id.
   */
  protected drop(event: CdkDragDrop<unknown, unknown, string>): void {
    this.chat.moveTab(event.item.data, event.currentIndex);
  }
}

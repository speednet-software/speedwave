import { ChangeDetectionStrategy, Component, inject } from '@angular/core';
import { ProjectSquareComponent } from '../../project-switcher/project-square.component';
import { ChatStateService } from '../../services/chat-state.service';

/** Project of the active chat tab, read-only: a tab never changes its project. */
@Component({
  selector: 'app-chat-header-project',
  imports: [ProjectSquareComponent],
  changeDetection: ChangeDetectionStrategy.OnPush,
  host: { class: 'inline-flex min-w-0' },
  template: `
    @if (chat.activeTabProject(); as project) {
      <span
        class="mono inline-flex max-w-[220px] items-center gap-1.5 text-[11px] text-[var(--ink-dim)]"
        data-testid="chat-header-project"
        title="Project of the active tab"
      >
        <app-project-square [name]="project" size="sm" />
        <span class="truncate">{{ project }}</span>
      </span>
    }
  `,
})
export class ChatHeaderProjectComponent {
  protected readonly chat = inject(ChatStateService);
}

import { ChangeDetectionStrategy, Component, computed, input } from '@angular/core';

import { IconComponent } from '../../shared/icon.component';
import { ProjectSquareComponent } from '../../project-switcher/project-square.component';
import type { ChatTabRow } from './chat-tab-row';

/**
 * A chat tab's dot, title and `ended` badge. The dot pulses while the tab streams and stays solid
 * (red for an error) while the tab holds an unseen session event, whose title is also bold.
 */
@Component({
  selector: 'app-chat-tab-label',
  imports: [IconComponent, ProjectSquareComponent],
  changeDetection: ChangeDetectionStrategy.OnPush,
  host: { class: 'flex min-w-0 flex-1 items-center gap-1.5' },
  template: `
    <app-project-square [name]="row().project" />
    @if (row().readOnly) {
      <app-icon
        name="lock"
        class="h-3 w-3 text-[var(--ink-mute)]"
        data-testid="chat-tab-read-only"
        aria-label="Read-only project"
      />
    }
    @if (row().failed) {
      <span
        class="h-1.5 w-1.5 flex-shrink-0 rounded-full bg-[var(--red)]"
        data-testid="chat-tab-failed"
        aria-hidden="true"
      ></span>
    } @else if (row().starting) {
      <span
        class="h-1.5 w-1.5 flex-shrink-0 animate-pulse rounded-full bg-[var(--ink-mute)]"
        data-testid="chat-tab-starting"
        aria-hidden="true"
      ></span>
    } @else if (row().streaming) {
      <span
        class="h-1.5 w-1.5 flex-shrink-0 animate-pulse rounded-full bg-[var(--accent)]"
        data-testid="chat-tab-streaming"
        aria-hidden="true"
      ></span>
    } @else if (row().unseen; as unseen) {
      <span
        class="h-1.5 w-1.5 flex-shrink-0 rounded-full"
        [class]="unseen === 'session_error' ? 'bg-[var(--red)]' : 'bg-[var(--accent)]'"
        data-testid="chat-tab-unseen"
        [attr.data-kind]="unseen"
        aria-hidden="true"
      ></span>
    }
    <span class="truncate text-[12px]" data-testid="chat-tab-title" [class]="titleClass()">
      {{ row().title }}
    </span>
    @if (row().ended) {
      <span class="pill flex-shrink-0" data-testid="chat-tab-ended">ended</span>
    }
  `,
})
export class ChatTabLabelComponent {
  /** The tab to show. */
  readonly row = input.required<ChatTabRow>();
  /** Full-contrast title without an unseen event (the active tab in the strip, every switcher row). */
  readonly emphasized = input(false);

  protected readonly titleClass = computed(() => {
    if (this.row().failed) return 'text-[var(--red)]';
    if (this.row().unseen) return 'font-bold text-[var(--ink)]';
    return this.emphasized() ? 'text-[var(--ink)]' : 'text-[var(--ink-mute)]';
  });
}

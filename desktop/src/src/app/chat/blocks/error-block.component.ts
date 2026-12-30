import { ChangeDetectionStrategy, Component, computed, inject, input, output } from '@angular/core';
import { Router } from '@angular/router';
import type { ErrorBlockKind } from '../../models/chat';
import { HarnessService } from '../../services/harness.service';
import { projectSectionPath } from '../../projects/project-sections';
import { ChatStateService } from '../../services/chat-state.service';

/** Visual shape for an error block — drives which Tailwind classes get applied. */
type ErrorShape = 'red-timeline' | 'gray-timeline' | 'amber-timeline';

/** Metadata table keyed by error kind: single source of truth for label, shape, and explanation. */
const ERROR_META: Record<
  ErrorBlockKind,
  { shape: ErrorShape; label: string; action?: string; explanation?: string }
> = {
  rate_limit: { shape: 'red-timeline', label: '⚠ rate_limit' },
  network: { shape: 'red-timeline', label: '⚠ network_error' },
  session_exited: {
    shape: 'red-timeline',
    label: '⚠ session_exited',
    action: 'restart container',
  },
  broken_pipe: {
    shape: 'red-timeline',
    label: '⚠ broken_pipe',
    action: 'retry',
  },
  api_server_interrupted: {
    shape: 'red-timeline',
    label: '⚠ api_interrupted',
    explanation:
      'The API server interrupted the response mid-stream (an API-side error, not a Speedwave failure). The content above may be incomplete. Retry the message.',
  },
  connection_interrupted: {
    shape: 'red-timeline',
    label: '⚠ connection_interrupted',
    explanation:
      'The connection to the API dropped mid-response (network, VPN, or the server closed the connection). The content above may be incomplete. Retry the message.',
  },
  response_stalled: {
    shape: 'red-timeline',
    label: '⚠ response_stalled',
    explanation:
      'The API stopped sending the response and {harness} stopped waiting for it. The content above may be incomplete. Retry the message.',
  },
  host_slept: {
    shape: 'red-timeline',
    label: '⚠ host_slept',
    explanation:
      'The computer went to sleep mid-response and the stream was interrupted. The content above may be incomplete. Retry the message.',
  },
  generic: { shape: 'red-timeline', label: '⚠ error' },
  stopped_by_user: { shape: 'gray-timeline', label: '■ stopped by user' },
  no_active_project: {
    shape: 'amber-timeline',
    label: 'no active project',
    action: 'switch project',
  },
  session_starting: {
    shape: 'amber-timeline',
    label: 'session starting',
    action: 'retry',
  },
  auth_required: {
    shape: 'amber-timeline',
    label: 'auth required',
    action: 'open settings',
  },
};

/** Renders a chat error in one of three timeline shapes: red, amber, or gray. */
@Component({
  selector: 'app-error-block',
  changeDetection: ChangeDetectionStrategy.OnPush,
  host: { class: 'block my-2' },
  template: `
    <div
      data-testid="error-block"
      role="alert"
      [attr.aria-live]="isStopped() ? 'polite' : 'assertive'"
      [attr.data-kind]="kind()"
      class="mono pl-4 text-[12.5px] border-l-2"
      [class]="wrapperClass()"
    >
      <div class="flex items-center gap-2">
        <span data-testid="error-label" class="font-medium" [class]="labelClass()">
          {{ label() }}
        </span>
        <span data-testid="error-content" class="min-w-0 break-words">{{ content() }}</span>
        @if (actionLabel()) {
          <button
            type="button"
            data-testid="error-action"
            class="mono ml-2 text-[12.5px] text-[var(--accent)] hover:underline"
            (click)="onAction()"
          >
            {{ actionLabel() }} &rarr;
          </button>
        }
      </div>
      @if (explanation(); as text) {
        <div data-testid="error-explanation" class="mt-1 opacity-70">{{ text }}</div>
      }
    </div>
  `,
})
export class ErrorBlockComponent {
  /** Error message content displayed next to the kind label. */
  readonly content = input.required<string>();

  /** Discriminator driving both shape and label; missing/invalid normalised to `'generic'`. */
  readonly kind = input<ErrorBlockKind>('generic');

  /** Parent can listen for user clicks on the inline action button. */
  readonly actioned = output<void>();

  private readonly router = inject(Router);
  private readonly harness = inject(HarnessService);
  private readonly chat = inject(ChatStateService);

  /** Resolved kind, never `undefined` — used by every downstream computed. */
  private readonly resolvedKind = computed<ErrorBlockKind>(() => this.kind() ?? 'generic');

  /** Metadata lookup for the current kind — single source of truth for label/shape/action. */
  private readonly meta = computed(() => ERROR_META[this.resolvedKind()]);

  /** Passive failures render as red timeline events. */
  readonly isRedTimeline = computed(() => this.meta().shape === 'red-timeline');

  /** "stopped by user" renders as a muted gray timeline event. */
  readonly isStopped = computed(() => this.meta().shape === 'gray-timeline');

  /** Operator-recoverable hints render as amber timeline events. */
  readonly isAmberTimeline = computed(() => this.meta().shape === 'amber-timeline');

  /** Alias for `isAmberTimeline`. */
  readonly isCallout = computed(() => this.isAmberTimeline());

  /** True when any of the three timeline variants applies (always, post-rewrite). */
  readonly isTimeline = computed(
    () => this.isRedTimeline() || this.isStopped() || this.isAmberTimeline()
  );

  /** Short mono label shown before the content string (e.g. "⚠ rate_limit"). */
  readonly label = computed<string>(() => this.meta().label);

  /** Action button label — empty string hides the button when no action applies. */
  readonly actionLabel = computed<string>(() => this.meta().action ?? '');

  /** Second line under the content explaining the cause; absent hides the line entirely. */
  readonly explanation = computed<string | undefined>(() =>
    this.meta().explanation?.replace('{harness}', this.harness.name())
  );

  /** Tailwind classes for the wrapper border + foreground colour. */
  readonly wrapperClass = computed<string>(() => {
    if (this.isStopped()) {
      return 'border-[var(--ink-mute)]/50 text-[var(--ink-mute)]';
    }
    if (this.isAmberTimeline()) {
      return 'border-[var(--amber)]/50 text-[var(--amber)]';
    }
    return 'border-red-500/50 text-red-300';
  });

  /** Tailwind class for the leading label span. */
  readonly labelClass = computed<string>(() => {
    if (this.isStopped()) return 'text-[var(--ink-dim)]';
    if (this.isAmberTimeline()) return 'text-[var(--amber)]';
    return 'text-red-400';
  });

  /** Forwards the user's click on the inline action button to the parent. */
  onAction(): void {
    if (this.resolvedKind() === 'auth_required') {
      void this.router.navigateByUrl(projectSectionPath(this.chat.activeTabProject(), 'llm'));
    }
    this.actioned.emit();
  }
}

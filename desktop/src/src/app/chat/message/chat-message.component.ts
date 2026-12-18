import { ChangeDetectionStrategy, Component, computed, inject, input, output } from '@angular/core';
import type { ChatMessage, MessageBlock } from '../../models/chat';
import { ToolNormalizerService } from '../../services/tool-normalizer.service';
import { SpinIconComponent } from '../../shared/spin-icon.component';
import { TextBlockComponent } from '../blocks/text-block.component';
import { toolSummary } from '../blocks/tool-summary';
import {
  LIVE_MESSAGE_ID,
  messageId,
  segmentBlocks,
  type WorkStepsGroup,
} from '../blocks/work-steps';
import { ErrorBlockComponent } from '../blocks/error-block.component';
import { AskUserBlockComponent } from '../blocks/ask-user-block.component';
import { PermissionPromptComponent } from '../blocks/permission-prompt.component';
import { ControlChipComponent } from '../blocks/control-chip.component';
import { UserMessageComponent } from './user-message.component';
import { MessageActionsComponent } from './message-actions.component';
import { MessageMetadataComponent } from './message-metadata.component';

type SegmentView =
  | { kind: 'block'; trackId: string; block: MessageBlock; index: number; last: boolean }
  | {
      kind: 'steps';
      trackId: string;
      group: WorkStepsGroup;
      currentLabel: string;
      stepsLabel: string;
      errorsLabel: string;
    };

/** Renders a single chat message in the terminal-minimal layout. */
@Component({
  selector: 'app-chat-message',
  imports: [
    TextBlockComponent,
    SpinIconComponent,
    ErrorBlockComponent,
    AskUserBlockComponent,
    PermissionPromptComponent,
    ControlChipComponent,
    UserMessageComponent,
    MessageActionsComponent,
    MessageMetadataComponent,
  ],
  changeDetection: ChangeDetectionStrategy.OnPush,
  host: { class: 'flex w-full flex-col items-stretch' },
  template: `
    @if (role() === 'user') {
      <article data-testid="chat-message" [attr.data-role]="role()">
        <app-user-message [blocks]="blocks()" [editedAt]="editedAt()" [timestamp]="timestamp()" />
      </article>
    } @else {
      <article data-testid="chat-message" [attr.data-role]="role()">
        <div class="text-[14px] leading-[1.7] text-[var(--ink)]">
          @for (view of views(); track view.trackId) {
            @if (view.kind === 'steps') {
              <button
                type="button"
                class="pill my-2 cursor-pointer hover:border-[var(--line-strong)]"
                data-testid="work-steps-pill"
                [attr.data-running]="view.group.running ? 'true' : null"
                (click)="stepsOpened.emit(view.group)"
              >
                @if (view.group.running) {
                  <app-spin-icon class="h-3 w-3" />
                  <span>working · {{ view.currentLabel }}</span>
                } @else {
                  <span>{{ view.stepsLabel }}</span>
                  @if (view.errorsLabel) {
                    <span>·</span>
                    <span class="text-red-400" data-testid="work-steps-errors">{{
                      view.errorsLabel
                    }}</span>
                  }
                }
              </button>
            } @else {
              @let block = view.block;
              @switch (block.type) {
                @case ('text') {
                  <app-text-block
                    [content]="block.content"
                    [streaming]="streaming() && view.last"
                  />
                }
                @case ('ask_user') {
                  <app-ask-user-block
                    [question]="block.question"
                    (answered)="questionAnswered.emit($event)"
                  />
                }
                @case ('error') {
                  <app-error-block [content]="block.content" [kind]="block.kind ?? 'generic'" />
                }
                @case ('permission_prompt') {
                  <app-permission-prompt
                    [command]="block.command"
                    [description]="block.description ?? ''"
                    (decided)="onPermissionDecided(view.index, $event)"
                  />
                }
                @case ('chip') {
                  <app-control-chip [command]="block.command" [argument]="block.argument" />
                }
              }
            }
          }
          @if (streaming() && !lastBlockIsText()) {
            <span data-testid="cursor" class="caret ml-0.5" aria-hidden="true"></span>
          }
        </div>

        @if (!streaming() && entry()) {
          <app-message-metadata [entry]="entry()!" [precedingEdited]="precedingEdited()" />
        }

        @if (!streaming() && entry() && entryIndex() !== null) {
          <app-message-actions [entryIndex]="entryIndex()!" [isLast]="isLast()" />
        }
      </article>
    }
  `,
})
export class ChatMessageComponent {
  readonly blocks = input.required<readonly MessageBlock[]>();
  readonly role = input<'user' | 'assistant'>('assistant');
  readonly streaming = input(false);
  readonly editedAt = input<number | undefined>(undefined);
  readonly timestamp = input(0);
  readonly entryIndex = input<number | null>(null);
  readonly isLast = input(false);
  readonly entry = input<ChatMessage | undefined>(undefined);
  readonly precedingEdited = input(false);
  readonly stepsOpened = output<WorkStepsGroup>();
  readonly questionAnswered = output<{ toolId: string; questionIdx: number; value: string }>();
  readonly permissionDecided = output<{
    blockIndex: number;
    decision: 'allow_once' | 'allow_always' | 'deny';
  }>();

  private readonly normalizer = inject(ToolNormalizerService);

  protected readonly views = computed<readonly SegmentView[]>(() => {
    const entry = this.entry();
    const id = entry ? messageId(entry) : LIVE_MESSAGE_ID;
    const segments = segmentBlocks(id, this.blocks(), this.streaming());
    return segments.map((segment, i): SegmentView => {
      if (segment.kind === 'block') {
        return {
          kind: 'block',
          trackId: `block:${segment.index}`,
          block: segment.block,
          index: segment.index,
          last: i === segments.length - 1,
        };
      }
      const { group } = segment;
      return {
        kind: 'steps',
        trackId: `steps:${group.key}`,
        group,
        currentLabel: this.currentStepLabel(group),
        stepsLabel: `${group.stepCount} ${group.stepCount === 1 ? 'step' : 'steps'}`,
        errorsLabel:
          group.errorCount === 0
            ? ''
            : `${group.errorCount} ${group.errorCount === 1 ? 'error' : 'errors'}`,
      };
    });
  });

  readonly lastBlockIsText = computed<boolean>(() => {
    const b = this.blocks();
    return b.length > 0 && b[b.length - 1].type === 'text';
  });

  readonly formattedTime = computed<string>(() => {
    const ts = this.timestamp();
    if (!ts) return '';
    const date = new Date(ts);
    const hh = String(date.getHours()).padStart(2, '0');
    const mm = String(date.getMinutes()).padStart(2, '0');
    return `${hh}:${mm}`;
  });

  /**
   * Forwards a permission decision upstream, tagged with the `permission_prompt` block's index within this message.
   * @param blockIndex - Index of the `permission_prompt` block within this message.
   * @param decision - The user's decision for the prompt.
   */
  onPermissionDecided(blockIndex: number, decision: 'allow_once' | 'allow_always' | 'deny'): void {
    this.permissionDecided.emit({ blockIndex, decision });
  }

  private currentStepLabel(group: WorkStepsGroup): string {
    const current = group.blocks[group.blocks.length - 1];
    if (current.type === 'thinking') return 'thinking';
    const { tool_name, input_json } = current.tool;
    const summary = toolSummary(this.normalizer.normalize(tool_name, input_json));
    return summary ? `${tool_name} ${summary}` : tool_name;
  }
}

import { ChangeDetectionStrategy, Component, computed, input, output } from '@angular/core';
import type { ChatMessage, MessageBlock } from '../../models/chat';
import { SpinIconComponent } from '../../shared/spin-icon.component';
import { TextBlockComponent } from '../blocks/text-block.component';
import {
  splitTurn,
  workStepsLabel,
  type WorkStepsGroup,
  type WorkStepsLabel,
} from '../blocks/work-steps';
import { ErrorBlockComponent } from '../blocks/error-block.component';
import { AskUserBlockComponent } from '../blocks/ask-user-block.component';
import { PermissionPromptComponent } from '../blocks/permission-prompt.component';
import { ControlChipComponent } from '../blocks/control-chip.component';
import { UserMessageComponent } from './user-message.component';
import { MessageActionsComponent } from './message-actions.component';
import { MessageMetadataComponent } from './message-metadata.component';

interface ChatBlockView {
  block: MessageBlock;
  index: number;
  last: boolean;
}

interface PillView {
  group: WorkStepsGroup;
  label: WorkStepsLabel;
}

interface TurnView {
  chatBlocks: readonly ChatBlockView[];
  pill: PillView | null;
}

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
          @for (view of turn().chatBlocks; track view.index) {
            @let block = view.block;
            @switch (block.type) {
              @case ('text') {
                <app-text-block [content]="block.content" [streaming]="streaming() && view.last" />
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
          @if (turn().pill; as pill) {
            <button
              type="button"
              class="pill my-2 cursor-pointer hover:border-[var(--line-strong)]"
              data-testid="work-steps-pill"
              [attr.data-running]="pill.group.running ? 'true' : null"
              (click)="stepsOpened.emit(pill.group)"
            >
              @if (pill.group.running) {
                <app-spin-icon class="spin-steady h-3 w-3" />
              }
              <span>{{ pill.label.text }}</span>
              @if (pill.label.errors) {
                <span>·</span>
                <span class="text-red-400" data-testid="work-steps-errors">{{
                  pill.label.errors
                }}</span>
              }
            </button>
          }
          @if (streaming() && !lastBlockIsText() && !turn().pill) {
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

  protected readonly turn = computed<TurnView>(() => {
    const blocks = this.blocks();
    const { chatBlocks, group } = splitTurn(this.entryIndex(), blocks, this.streaming());
    return {
      chatBlocks: chatBlocks.map(({ block, index }) => ({
        block,
        index,
        last: index === blocks.length - 1,
      })),
      pill: group && { group, label: workStepsLabel(group) },
    };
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
}

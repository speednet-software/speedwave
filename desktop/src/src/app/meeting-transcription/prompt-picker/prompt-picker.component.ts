import { DIALOG_DATA, Dialog, DialogRef } from '@angular/cdk/dialog';
import {
  ChangeDetectionStrategy,
  Component,
  ElementRef,
  afterNextRender,
  computed,
  inject,
  signal,
  viewChild,
} from '@angular/core';
import { Router } from '@angular/router';
import { firstValueFrom } from 'rxjs';

import type { TranscriptPrompt } from '../../models/transcript';
import type { SendTarget } from '../../services/transcription.service';
import { TRANSCRIPT_PROMPTS_FRAGMENT } from '../transcript-prompts';

const TYPE_AHEAD_RESET_MS = 700;

interface PromptPickerData {
  prompts: readonly TranscriptPrompt[];
  target: SendTarget;
}

/**
 * Asks which prompt a recording is attached with.
 * @param dialog - the CDK dialog service.
 * @param data - the prompts to choose from and where the transcript goes.
 * @param trigger - the button that asked; it gets focus back when the dialog closes.
 * @returns the chosen prompt, or undefined when the user closed the dialog.
 */
export function openPromptPicker(
  dialog: Dialog,
  data: PromptPickerData,
  trigger: HTMLElement | undefined
): Promise<TranscriptPrompt | undefined> {
  const ref = dialog.open<TranscriptPrompt | undefined, PromptPickerData, PromptPickerComponent>(
    PromptPickerComponent,
    {
      data,
      hasBackdrop: true,
      ariaModal: true,
      autoFocus: false,
      ariaLabelledBy: 'prompt-picker-title',
      restoreFocus: trigger ?? true,
      backdropClass: 'cdk-overlay-dark-backdrop',
    }
  );
  return firstValueFrom(ref.closed);
}

/** Dialog that lists the user's prompts with the full text of the active one. */
@Component({
  selector: 'app-prompt-picker',
  changeDetection: ChangeDetectionStrategy.OnPush,
  template: `
    <div
      class="w-[min(720px,92vw)] rounded-lg border border-[var(--line-strong)] bg-[var(--bg-1)] shadow-[0_24px_64px_rgba(0,0,0,0.5)]"
    >
      <div class="border-b border-[var(--line)] px-4 py-3">
        <div
          class="mono text-[10px] uppercase tracking-widest text-[var(--ink-mute)]"
          data-testid="prompt-picker-kicker"
        >
          {{ kicker }}
        </div>
        <h3 id="prompt-picker-title" class="view-title view-title-section text-[var(--ink)]">
          Choose a prompt
        </h3>
      </div>

      <div class="grid grid-cols-[14rem_1fr]">
        <ul
          role="listbox"
          tabindex="0"
          #list
          aria-label="Prompts"
          class="m-0 max-h-[50vh] list-none overflow-y-auto border-r border-[var(--line)] p-1"
          [attr.aria-activedescendant]="optionId(activeIndex())"
          data-testid="prompt-picker-list"
          (keydown)="onKeydown($event)"
          (click)="onListClick($event)"
          (dblclick)="onListDoubleClick($event)"
        >
          @for (prompt of prompts; track $index) {
            <li
              role="option"
              class="cursor-pointer truncate rounded px-2.5 py-1.5 text-[12.5px] text-[var(--ink)] hover:bg-[var(--bg-3)] [&.is-active]:bg-[var(--bg-2)]"
              [id]="optionId($index)"
              [class.is-active]="$index === activeIndex()"
              [attr.aria-selected]="$index === activeIndex()"
              [attr.data-index]="$index"
              [attr.data-testid]="'prompt-picker-option-' + $index"
            >
              {{ prompt.name }}
            </li>
          }
        </ul>
        <div
          tabindex="0"
          role="region"
          aria-label="Prompt text"
          class="max-h-[50vh] overflow-y-auto whitespace-pre-wrap px-4 py-3 text-[12.5px] leading-relaxed text-[var(--ink-dim)]"
          data-testid="prompt-picker-preview"
        >
          {{ active().text }}
        </div>
      </div>

      <div class="flex items-center gap-2 border-t border-[var(--line)] px-4 py-3">
        <button
          type="button"
          class="mono text-[12px] text-[var(--ink-dim)] underline"
          data-testid="prompt-picker-manage"
          (click)="manage()"
        >
          Manage prompts...
        </button>
        <button
          type="button"
          class="mono ml-auto rounded border border-[var(--line-strong)] bg-[var(--bg-2)] px-3 py-1.5 text-[12px] text-[var(--ink)] hover:bg-[var(--bg-3)]"
          data-testid="prompt-picker-cancel"
          (click)="cancel()"
        >
          Cancel
        </button>
        <button
          type="button"
          class="mono rounded bg-[var(--accent)] px-3 py-1.5 text-[12px] font-semibold text-[var(--on-accent)] hover:opacity-90"
          data-testid="prompt-picker-attach"
          (click)="choose(active())"
        >
          Attach
        </button>
      </div>
      <div
        class="mono flex items-center gap-4 border-t border-[var(--line)] px-4 py-2 text-[10px] text-[var(--ink-mute)]"
      >
        <span><span class="kbd">↑↓</span> choose</span>
        <span><span class="kbd">↵</span> attach</span>
        <span><span class="kbd">esc</span> cancel</span>
      </div>
    </div>
  `,
})
class PromptPickerComponent {
  private readonly ref = inject<DialogRef<TranscriptPrompt | undefined>>(DialogRef);
  private readonly router = inject(Router);
  private readonly data = inject<PromptPickerData>(DIALOG_DATA);
  private readonly list = viewChild.required<ElementRef<HTMLElement>>('list');
  private typed = '';
  private lastTypedAt = 0;

  protected readonly prompts = this.data.prompts;
  protected readonly kicker = `attach to ${this.data.target === 'new-chat' ? 'new' : 'current'} chat`;
  protected readonly activeIndex = signal(0);
  protected readonly active = computed(() => this.prompts[this.activeIndex()]);

  constructor() {
    afterNextRender(() => this.list().nativeElement.focus());
  }

  protected onKeydown(event: KeyboardEvent): void {
    const last = this.prompts.length - 1;
    const handlers: Record<string, () => void> = {
      ArrowDown: () => this.activeIndex.update((i) => (i === last ? 0 : i + 1)),
      ArrowUp: () => this.activeIndex.update((i) => (i === 0 ? last : i - 1)),
      Home: () => this.activeIndex.set(0),
      End: () => this.activeIndex.set(last),
      Enter: () => this.choose(this.active()),
    };
    const handler = handlers[event.key];
    if (handler) {
      event.preventDefault();
      handler();
    } else if (event.key.length === 1 && !event.ctrlKey && !event.metaKey && !event.altKey) {
      this.jumpTo(event.key);
    }
  }

  protected onListClick(event: MouseEvent): void {
    const index = this.optionIndexOf(event);
    if (index !== null) this.activeIndex.set(index);
  }

  protected onListDoubleClick(event: MouseEvent): void {
    const index = this.optionIndexOf(event);
    if (index !== null) this.choose(this.prompts[index]);
  }

  protected choose(prompt: TranscriptPrompt): void {
    this.ref.close(prompt);
  }

  protected cancel(): void {
    this.ref.close(undefined);
  }

  protected manage(): void {
    this.ref.close(undefined);
    void this.router.navigate(['/settings'], { fragment: TRANSCRIPT_PROMPTS_FRAGMENT });
  }

  protected optionId(index: number): string {
    return `prompt-picker-option-${index}`;
  }

  private optionIndexOf(event: MouseEvent): number | null {
    const option = (event.target as Element).closest('[role="option"]');
    return option ? Number(option.getAttribute('data-index')) : null;
  }

  private jumpTo(character: string): void {
    const now = Date.now();
    this.typed = (now - this.lastTypedAt > TYPE_AHEAD_RESET_MS ? '' : this.typed) + character;
    this.lastTypedAt = now;
    const needle = this.typed.toLowerCase();
    const from = this.activeIndex() + (this.typed.length === 1 ? 1 : 0);
    const order = this.prompts.map((_, i) => (from + i) % this.prompts.length);
    const match = order.find((i) => this.prompts[i].name.toLowerCase().startsWith(needle));
    if (match !== undefined) this.activeIndex.set(match);
  }
}

import {
  ChangeDetectionStrategy,
  Component,
  DestroyRef,
  ElementRef,
  Injector,
  OnInit,
  afterNextRender,
  computed,
  inject,
  signal,
} from '@angular/core';

import type { Language, TranscriptPrompt } from '../../models/transcript';
import {
  MAX_TRANSCRIPT_PROMPTS,
  TRANSCRIPT_PROMPTS_FRAGMENT,
  TRANSCRIPT_PROMPT_TEXT_MAX_CHARS,
  promptErrors,
  trimmedLength,
  trimmedText,
  type PromptErrors,
} from '../../meeting-transcription/transcript-prompts';
import { TranscriptPromptsService } from '../../services/transcript-prompts.service';
import { SettingsDirtyService } from '../settings-dirty.service';

interface DraftRow {
  key: number;
  name: string;
  text: string;
  removed: boolean;
  touched: boolean;
}

const COUNTER_FROM_CHARS = 9000;
const FIX_FIELDS_HINT = 'Fix the highlighted fields to save';
const FILL_FIELDS_HINT = 'Complete the open prompt to save';
const BUILT_IN_LANGUAGES: readonly { language: Language; label: string }[] = [
  { language: 'en', label: 'English' },
  { language: 'pl', label: 'Polish' },
];
const BUTTON =
  'mono rounded border border-[var(--line-strong)] bg-[var(--bg-2)] px-2 py-1 text-[11px] text-[var(--ink)] hover:bg-[var(--bg-3)] disabled:cursor-not-allowed disabled:opacity-40';
const FIELD =
  'w-full rounded border border-[var(--line)] bg-[var(--bg)] px-2 py-1 text-[12px] text-[var(--ink)]';

/** Settings card for the chat prompts. */
@Component({
  selector: 'app-transcript-prompts-card',
  changeDetection: ChangeDetectionStrategy.OnPush,
  host: { class: 'block' },
  template: `
    <div
      id="${TRANSCRIPT_PROMPTS_FRAGMENT}"
      class="mt-4 rounded border border-[var(--line)] bg-[var(--bg-1)] px-3 py-3"
      data-testid="transcript-prompts"
    >
      <div class="mono mb-2 text-[11px] uppercase tracking-wider text-[var(--ink-mute)]">
        Prompts for chat
      </div>
      <p class="sr-only" aria-live="polite" data-testid="prompts-announcement">
        {{ announcement() }}
      </p>

      @if (loadError(); as failure) {
        <p class="text-[11px] text-[var(--red)]" data-testid="prompts-load-error">
          Could not read your prompts: {{ failure }}
        </p>
        <button type="button" [class]="button" data-testid="prompts-retry" (click)="load()">
          Retry
        </button>
      } @else if (loaded()) {
        <p class="mb-2 text-[11px] leading-relaxed text-[var(--ink-mute)]">{{ caption() }}</p>

        @if (livePrompts().length === 0) {
          <div data-testid="prompts-empty">
            <p class="text-[12px] text-[var(--ink)]">
              No prompts of your own yet. Attach to new chat and Attach to current chat use the
              built-in prompt, in the language of the recording (English or Polish).
            </p>
            <details class="mt-2" data-testid="prompts-builtin">
              <summary class="cursor-pointer select-none text-[11.5px] text-[var(--ink-dim)]">
                Show built-in prompt
              </summary>
              @for (entry of builtInLanguages; track entry.language) {
                <div class="mono mt-2 text-[10px] uppercase text-[var(--ink-mute)]">
                  {{ entry.label }}
                </div>
                <p class="mt-1 whitespace-pre-wrap text-[11.5px] text-[var(--ink-dim)]">
                  {{ builtIn(entry.language) }}
                </p>
              }
            </details>
          </div>
        }

        <ul class="m-0 list-none space-y-2 p-0">
          @for (row of rows(); track row.key; let i = $index) {
            <li
              class="rounded border border-[var(--line)] bg-[var(--bg-2)] px-3 py-2"
              [attr.data-testid]="'prompt-row-' + i"
            >
              @if (row.removed) {
                <div
                  class="flex items-center justify-between gap-3 text-[12px] text-[var(--ink-dim)]"
                >
                  <span>Removed "{{ label(row) }}"</span>
                  <button
                    type="button"
                    [class]="button"
                    [disabled]="atLimit()"
                    [attr.data-testid]="'prompt-undo-' + i"
                    (click)="undoRemove(i)"
                  >
                    Undo
                  </button>
                </div>
              } @else {
                <div class="flex items-center justify-between gap-3">
                  <div class="min-w-0">
                    <div class="truncate text-[12px] text-[var(--ink)]">
                      {{ label(row) }}
                    </div>
                    <div class="truncate text-[11px] text-[var(--ink-mute)]">
                      {{ firstLine(row.text) }}
                    </div>
                  </div>
                  <div class="flex shrink-0 items-center gap-1">
                    <button
                      type="button"
                      [class]="button"
                      [attr.aria-label]="'Move ' + label(row) + ' up'"
                      [disabled]="isFirst(row)"
                      [attr.data-testid]="'prompt-up-' + i"
                      (click)="move(i, -1)"
                    >
                      ↑
                    </button>
                    <button
                      type="button"
                      [class]="button"
                      [attr.aria-label]="'Move ' + label(row) + ' down'"
                      [disabled]="isLast(row)"
                      [attr.data-testid]="'prompt-down-' + i"
                      (click)="move(i, 1)"
                    >
                      ↓
                    </button>
                    <button
                      type="button"
                      [class]="button"
                      [attr.aria-expanded]="expandedKey() === row.key"
                      [attr.aria-label]="'Edit ' + label(row)"
                      [attr.data-testid]="'prompt-edit-' + i"
                      (click)="toggleEditor(row)"
                    >
                      Edit
                    </button>
                    <button
                      type="button"
                      [class]="button"
                      [attr.aria-label]="'Delete ' + label(row)"
                      [attr.data-testid]="'prompt-delete-' + i"
                      (click)="remove(i)"
                    >
                      Delete
                    </button>
                  </div>
                </div>

                @if (expandedKey() !== row.key) {
                  @if (errorsOf(row); as errors) {
                    @if (errors.name || errors.text) {
                      <p
                        class="mt-1 text-[11px] text-[var(--red)]"
                        [attr.data-testid]="'prompt-row-error-' + i"
                      >
                        {{ errors.name }} {{ errors.text }}
                      </p>
                    }
                  }
                } @else {
                  <div class="mt-3 space-y-2">
                    <div>
                      <label
                        class="mb-1 block text-[11px] text-[var(--ink-dim)]"
                        [for]="'prompt-name-input-' + row.key"
                        >Name</label
                      >
                      <input
                        type="text"
                        autocomplete="off"
                        [class]="field"
                        [id]="'prompt-name-input-' + row.key"
                        [value]="row.name"
                        [attr.aria-invalid]="errorsOf(row).name ? 'true' : null"
                        [attr.aria-describedby]="
                          errorsOf(row).name ? 'prompt-name-error-' + row.key : null
                        "
                        [attr.data-testid]="'prompt-name-' + i"
                        (input)="setName(i, $event)"
                        (blur)="touch(i)"
                      />
                      @if (errorsOf(row).name; as message) {
                        <p
                          class="mt-1 text-[11px] text-[var(--red)]"
                          [id]="'prompt-name-error-' + row.key"
                          [attr.data-testid]="'prompt-name-error-' + i"
                        >
                          {{ message }}
                        </p>
                      }
                    </div>
                    <div>
                      <label
                        class="mb-1 block text-[11px] text-[var(--ink-dim)]"
                        [for]="'prompt-text-input-' + row.key"
                        >Prompt text</label
                      >
                      <textarea
                        rows="8"
                        [class]="field"
                        [id]="'prompt-text-input-' + row.key"
                        [value]="row.text"
                        [attr.aria-invalid]="errorsOf(row).text ? 'true' : null"
                        [attr.aria-describedby]="
                          errorsOf(row).text ? 'prompt-text-error-' + row.key : null
                        "
                        [attr.data-testid]="'prompt-text-' + i"
                        (input)="setText(i, $event)"
                        (blur)="touch(i)"
                      ></textarea>
                      @if (textLength(row) >= counterFrom) {
                        <p class="mt-1 text-[11px] text-[var(--ink-mute)]">
                          {{ textLength(row) }} / {{ textMax }}
                        </p>
                      }
                      @if (errorsOf(row).text; as message) {
                        <p
                          class="mt-1 text-[11px] text-[var(--red)]"
                          [id]="'prompt-text-error-' + row.key"
                          [attr.data-testid]="'prompt-text-error-' + i"
                        >
                          {{ message }}
                        </p>
                      }
                      <p class="mt-1 text-[11px] text-[var(--ink-mute)]">
                        When speakers are told apart, Speedwave adds one sentence about speaker
                        labels after your text. It is in the language of the recording, so a prompt
                        in another language stays in that language.
                      </p>
                    </div>
                    <div class="flex flex-wrap items-center gap-2">
                      <button
                        type="button"
                        [class]="button"
                        [attr.aria-expanded]="insertOpenKey() === row.key"
                        [attr.data-testid]="'prompt-insert-' + i"
                        (click)="toggleInsert(row)"
                      >
                        Insert built-in text
                      </button>
                      @if (insertOpenKey() === row.key) {
                        @for (entry of builtInLanguages; track entry.language) {
                          <button
                            type="button"
                            [class]="button"
                            [attr.data-testid]="'prompt-insert-' + entry.language + '-' + i"
                            (click)="insertBuiltIn(i, entry.language)"
                          >
                            {{ entry.label }}
                          </button>
                        }
                      }
                      <button
                        type="button"
                        [class]="button + ' ml-auto'"
                        [attr.data-testid]="'prompt-done-' + i"
                        (click)="closeEditor(i)"
                      >
                        Done
                      </button>
                    </div>
                  </div>
                }
              }
            </li>
          }
        </ul>

        <div class="mt-3 flex items-center gap-3">
          <button
            type="button"
            [class]="button"
            [disabled]="atLimit()"
            data-testid="prompts-add"
            (click)="add()"
          >
            Add prompt
          </button>
          @if (atLimit()) {
            <span class="text-[11px] text-[var(--ink-mute)]"
              >{{ limit }} of {{ limit }} prompts. Remove one to add another.</span
            >
          }
        </div>

        <div
          class="mt-4 flex flex-wrap items-center justify-end gap-3 border-t border-[var(--line)] pt-3"
        >
          @if (saveError(); as failure) {
            <span class="mr-auto text-[11px] text-[var(--red)]" data-testid="prompts-save-error">{{
              failure
            }}</span>
          } @else if (isDirty() && hasErrors()) {
            <span
              class="mr-auto text-[11px] text-[var(--ink-mute)]"
              data-testid="prompts-save-hint"
              >{{ hintText() }}</span
            >
          }
          @if (isDirty()) {
            <span class="text-[11px] text-[var(--amber)]" data-testid="prompts-unsaved"
              >Unsaved changes</span
            >
            <button
              type="button"
              class="mono text-[11px] text-[var(--ink-dim)] underline"
              data-testid="prompts-discard"
              (click)="discard()"
            >
              Discard
            </button>
          } @else if (justSaved()) {
            <span class="text-[11px] text-[var(--green)]" data-testid="prompts-saved">Saved</span>
          }
          <button
            type="button"
            class="mono rounded bg-[var(--accent)] px-4 py-1.5 text-[11px] text-[var(--on-accent)] disabled:cursor-not-allowed disabled:opacity-40"
            [disabled]="!canSave()"
            data-testid="prompts-save"
            (click)="onSave()"
          >
            {{ saving() ? 'Saving…' : 'Save' }}
          </button>
        </div>
      }
    </div>
  `,
})
export class TranscriptPromptsCardComponent implements OnInit {
  private readonly service = inject(TranscriptPromptsService);
  private readonly host = inject<ElementRef<HTMLElement>>(ElementRef);
  private readonly injector = inject(Injector);
  private nextKey = 0;

  protected readonly button = BUTTON;
  protected readonly field = FIELD;
  protected readonly builtInLanguages = BUILT_IN_LANGUAGES;
  protected readonly limit = MAX_TRANSCRIPT_PROMPTS;
  protected readonly textMax = TRANSCRIPT_PROMPT_TEXT_MAX_CHARS.toLocaleString('en-US');
  protected readonly counterFrom = COUNTER_FROM_CHARS;

  protected readonly rows = signal<readonly DraftRow[]>([]);
  protected readonly expandedKey = signal<number | null>(null);
  protected readonly insertOpenKey = signal<number | null>(null);
  protected readonly announcement = signal('');
  protected readonly loaded = signal(false);
  protected readonly loadError = signal('');
  protected readonly saving = signal(false);
  protected readonly saveError = signal('');
  protected readonly justSaved = signal(false);

  private readonly baseline = signal<readonly TranscriptPrompt[]>([]);

  protected readonly livePrompts = computed<TranscriptPrompt[]>(() =>
    this.rows()
      .filter((row) => !row.removed)
      .map(({ name, text }) => ({ name, text }))
  );
  private readonly liveRows = computed(() => this.rows().filter((row) => !row.removed));
  private readonly errorsByKey = computed(() => {
    const errors = promptErrors(this.livePrompts());
    return new Map(this.liveRows().map((row, i) => [row.key, errors[i]]));
  });

  private readonly visibleErrors = computed(() => {
    const expanded = this.expandedKey();
    const shown = new Map<number, PromptErrors>();
    this.liveRows().forEach((row) => {
      if (row.touched || expanded !== row.key)
        shown.set(row.key, this.errorsByKey().get(row.key) ?? {});
    });
    return shown;
  });

  protected readonly hasErrors = computed(() =>
    [...this.errorsByKey().values()].some((e) => e.name || e.text)
  );
  protected readonly hintText = computed(() =>
    [...this.visibleErrors().values()].some((e) => e.name || e.text)
      ? FIX_FIELDS_HINT
      : FILL_FIELDS_HINT
  );
  protected readonly isDirty = computed(
    () => JSON.stringify(this.livePrompts()) !== JSON.stringify(this.baseline())
  );
  protected readonly canSave = computed(
    () => this.isDirty() && !this.hasErrors() && !this.saving()
  );
  protected readonly atLimit = computed(() => this.liveRows().length >= MAX_TRANSCRIPT_PROMPTS);
  protected readonly caption = computed(() => {
    const count = this.liveRows().length;
    let text = 'Attach uses the built-in prompt until you add one of your own.';
    if (count === 1)
      text = 'Attach uses this prompt right away. Add another one to choose each time.';
    else if (count > 1)
      text = 'Attach asks which prompt to use. The order here is the order in the list.';
    return text;
  });

  constructor() {
    const unregister = inject(SettingsDirtyService).register({
      name: 'Meeting transcription prompts',
      isDirty: this.isDirty,
      save: () => this.save(),
    });
    inject(DestroyRef).onDestroy(unregister);
  }

  /** Reads the saved list. */
  async ngOnInit(): Promise<void> {
    await this.load();
  }

  protected async load(): Promise<void> {
    try {
      await this.service.refresh();
      this.seed(this.service.prompts());
      this.loadError.set('');
      this.loaded.set(true);
    } catch (e: unknown) {
      this.loadError.set(messageOf(e));
    }
  }

  protected onSave(): void {
    this.save().catch(() => undefined);
  }

  protected discard(): void {
    this.seed(this.baseline());
    this.saveError.set('');
  }

  protected add(): void {
    const row = this.newRow({ name: '', text: '' });
    this.edit((rows) => [...rows, row]);
    this.expandedKey.set(row.key);
    this.focus(`prompt-name-${this.rows().length - 1}`);
  }

  protected remove(index: number): void {
    this.updateRow(index, { removed: true });
    if (this.expandedKey() === this.rows()[index].key) this.expandedKey.set(null);
  }

  protected undoRemove(index: number): void {
    if (!this.atLimit()) this.updateRow(index, { removed: false });
  }

  protected move(index: number, delta: -1 | 1): void {
    const visible = this.rows().flatMap((row, i) => (row.removed ? [] : [i]));
    const from = visible.indexOf(index);
    const target = visible[from + delta];
    if (target === undefined) return;
    this.edit((rows) => {
      const next = [...rows];
      [next[index], next[target]] = [next[target], next[index]];
      return next;
    });
    const position = from + delta;
    this.announcement.set(
      `${this.label(this.rows()[target])} moved to position ${position + 1} of ${visible.length}`
    );
    const atEdge = delta < 0 ? position === 0 : position === visible.length - 1;
    const keepsDirection = !atEdge;
    const direction = delta < 0 === keepsDirection ? 'up' : 'down';
    this.focus(`prompt-${direction}-${target}`);
  }

  protected toggleEditor(row: DraftRow): void {
    this.expandedKey.update((key) => (key === row.key ? null : row.key));
    this.insertOpenKey.set(null);
  }

  protected closeEditor(index: number): void {
    this.updateRow(index, { touched: true });
    this.expandedKey.set(null);
    this.insertOpenKey.set(null);
    this.focus(`prompt-edit-${index}`);
  }

  protected toggleInsert(row: DraftRow): void {
    this.insertOpenKey.update((key) => (key === row.key ? null : row.key));
  }

  protected insertBuiltIn(index: number, language: Language): void {
    const current = this.rows()[index].text;
    const built = this.service.builtInText(language);
    this.updateRow(index, { text: current === '' ? built : `${current}\n\n${built}` });
    this.insertOpenKey.set(null);
  }

  protected setName(index: number, event: Event): void {
    this.updateRow(index, { name: (event.target as HTMLInputElement).value });
  }

  protected setText(index: number, event: Event): void {
    this.updateRow(index, { text: (event.target as HTMLTextAreaElement).value });
  }

  protected touch(index: number): void {
    this.updateRow(index, { touched: true });
  }

  protected builtIn(language: Language): string {
    return this.service.builtInText(language);
  }

  protected firstLine(text: string): string {
    return trimmedText(text).split('\n')[0];
  }

  protected textLength(row: DraftRow): number {
    return trimmedLength(row.text);
  }

  protected label(row: DraftRow): string {
    return trimmedText(row.name) || 'Untitled';
  }

  protected isFirst(row: DraftRow): boolean {
    return this.liveRows()[0]?.key === row.key;
  }

  protected isLast(row: DraftRow): boolean {
    return this.liveRows().at(-1)?.key === row.key;
  }

  protected errorsOf(row: DraftRow): PromptErrors {
    return this.visibleErrors().get(row.key) ?? {};
  }

  private async save(): Promise<void> {
    if (this.hasErrors()) {
      this.rows.update((rows) => rows.map((row) => ({ ...row, touched: true })));
      throw new Error(FIX_FIELDS_HINT);
    }
    this.saving.set(true);
    this.saveError.set('');
    try {
      const prompts = this.livePrompts();
      await this.service.save(prompts);
      this.seed(this.service.prompts());
      this.justSaved.set(true);
    } catch (e: unknown) {
      this.saveError.set(messageOf(e));
      throw e;
    } finally {
      this.saving.set(false);
    }
  }

  private seed(prompts: readonly TranscriptPrompt[]): void {
    this.rows.set(prompts.map((prompt) => this.newRow(prompt)));
    this.baseline.set(prompts);
    this.expandedKey.set(null);
    this.insertOpenKey.set(null);
    this.justSaved.set(false);
  }

  private newRow(prompt: TranscriptPrompt): DraftRow {
    return { key: this.nextKey++, ...prompt, removed: false, touched: false };
  }

  private updateRow(index: number, change: Partial<DraftRow>): void {
    this.edit((rows) => rows.map((row, i) => (i === index ? { ...row, ...change } : row)));
  }

  private edit(change: (rows: readonly DraftRow[]) => readonly DraftRow[]): void {
    this.rows.update(change);
    this.justSaved.set(false);
    this.saveError.set('');
  }

  private focus(testId: string): void {
    afterNextRender(
      () =>
        this.host.nativeElement.querySelector<HTMLElement>(`[data-testid="${testId}"]`)?.focus(),
      { injector: this.injector }
    );
  }
}

function messageOf(e: unknown): string {
  return e instanceof Error ? e.message : String(e);
}

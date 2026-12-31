import {
  AfterViewInit,
  ChangeDetectionStrategy,
  Component,
  ElementRef,
  Injector,
  ViewChild,
  afterNextRender,
  computed,
  effect,
  inject,
  input,
  output,
  signal,
} from '@angular/core';
import { toSignal } from '@angular/core/rxjs-interop';
import { FormControl, ReactiveFormsModule } from '@angular/forms';
import { CdkTextareaAutosize } from '@angular/cdk/text-field';
import {
  CdkConnectedOverlay,
  CdkOverlayOrigin,
  type ConnectedPosition,
} from '@angular/cdk/overlay';
import { SlashMenuComponent } from '../slash/slash-menu.component';
import { SlashService, isBlankOrSlashOnly } from '../slash/slash.service';
import type { SlashCommand } from '../../models/slash';
import { TooltipDirective } from '../../shared/tooltip.directive';
import { AttachmentStripComponent, type AttachmentViewModel } from './attachment-strip.component';
import { FileDropDirective, partitionItems, type DroppedItems } from './file-drop.directive';
import { ResizeHandleDirective } from './resize-handle.directive';
import {
  ModelSelectorComponent,
  type ModelSelection,
} from './model-selector/model-selector.component';
import { HarnessSelectorComponent } from './harness-selector/harness-selector.component';
import type { ModelChoice } from '../../models/llm-configuration';
import {
  ImagePreprocessorService,
  isSupportedImageType,
  type ModelClass,
} from '../../services/image-preprocessor.service';
import { FileAttachmentService } from '../../services/file-attachment.service';
import { ChatStateService } from '../../services/chat-state.service';
import type { ChatAttachment } from '../../models/chat';
import { ComposerAttachments } from './composer-attachments';
import { AttachMenuComponent, type PickedFiles } from './attach-menu.component';

const SLASH_TRIGGER = /^(\s*)\/([^\s/]*)$/;
const COMMAND_TEXT = /^\s*\//;

const MIN_COMPOSER_HEIGHT_PX = 56;

const MAX_COMPOSER_HEIGHT_FRACTION = 0.6;

const PLAN_MODE_PREFIX =
  '[Plan mode] Produce a plan only — do NOT modify files, do NOT run tools that mutate state. Then ask me to confirm before acting.\n\n';

/**
 * Stateless composer: attach menu, textarea, slash button, slash-menu popover, send button.
 */
@Component({
  selector: 'app-composer',
  imports: [
    ReactiveFormsModule,
    SlashMenuComponent,
    CdkTextareaAutosize,
    CdkConnectedOverlay,
    CdkOverlayOrigin,
    TooltipDirective,
    AttachmentStripComponent,
    FileDropDirective,
    ResizeHandleDirective,
    ModelSelectorComponent,
    HarnessSelectorComponent,
    AttachMenuComponent,
  ],
  changeDetection: ChangeDetectionStrategy.OnPush,
  host: { class: 'relative block min-w-0' },
  template: `
    @if (queuedText()) {
      <div
        data-testid="composer-queued"
        class="mono mb-2 flex items-center gap-2 rounded ring-1 ring-[var(--accent)]/40 bg-[var(--accent)]/[0.06] px-3 py-1.5 text-[11px] text-[var(--ink-dim)]"
      >
        <span class="text-[var(--accent)]">queued:</span>
        <span class="truncate" data-testid="composer-queued-text">{{ queuedPreview() }}</span>
        <button
          type="button"
          data-testid="composer-queued-cancel"
          class="ml-auto rounded px-1 text-[var(--ink-mute)] hover:text-[var(--ink)]"
          aria-label="Cancel queued message"
          (click)="queueCancelled.emit()"
        >
          ×
        </button>
      </div>
    }
    <app-attachment-strip
      [attachments]="attachmentViewModels()"
      (remove)="removeAttachment($event)"
    />
    @if (transcriptName()) {
      <div
        data-testid="composer-transcript"
        class="mono mb-2 flex items-center gap-2 rounded ring-1 ring-[var(--accent)]/40 bg-[var(--accent)]/[0.06] px-3 py-1.5 text-[11px] text-[var(--ink-dim)]"
      >
        <span class="shrink-0 text-[var(--accent)]">Transcript:</span>
        <span
          class="max-w-[50%] shrink-0 truncate text-[var(--ink)]"
          data-testid="composer-transcript-name"
          >{{ transcriptName() }}</span
        >
        <span class="truncate text-[var(--ink-mute)]"
          >· sent with your next message to your configured LLM provider</span
        >
        <button
          type="button"
          data-testid="composer-transcript-detach"
          class="ml-auto rounded px-1 text-[var(--ink-mute)] hover:text-[var(--ink)]"
          aria-label="Detach meeting transcript"
          (click)="transcriptDetached.emit()"
        >
          ×
        </button>
      </div>
    }
    @if (attachmentDraft().error()) {
      <div
        data-testid="composer-attachment-error"
        role="alert"
        class="mb-2 whitespace-pre-line rounded border border-red-500/40 bg-red-500/10 px-3 py-1.5 text-[11px] text-red-300"
      >
        {{ attachmentDraft().error() }}
      </div>
    }
    <div class="sr-only" aria-live="polite" data-testid="composer-attachment-announce">
      {{ attachmentDraft().announcement() }}
    </div>
    <div
      appFileDrop
      #fileDrop="appFileDrop"
      [disabled]="disabled()"
      (dropped)="onDropped($event)"
      class="relative rounded border border-[var(--line)] bg-[var(--bg-1)] focus-within:border-[var(--accent)]"
      [class.ring-2]="fileDrop.isDragging()"
      [class.ring-[var(--accent)]]="fileDrop.isDragging()"
    >
      @if (fileDrop.isDragging()) {
        <div
          class="pointer-events-none absolute inset-0 z-10 flex items-center justify-center rounded bg-[var(--accent)]/10 text-[12px] font-medium text-[var(--accent)]"
        >
          Drop files to attach
        </div>
      }
      <div
        appResizeHandle
        [disabled]="disabled()"
        (resizeStart)="onResizeStart()"
        (resizeBy)="onResizeBy($event)"
        (resizeEnd)="onResizeEnd()"
        (resizeReset)="onResizeReset()"
        data-testid="composer-resize-handle"
        aria-label="Resize message input (drag or arrow keys; double-click to auto-size)"
        [attr.aria-valuenow]="resizeValueNow()"
        [attr.aria-valuemin]="resizeValueNow() !== null ? minResizePx : null"
        [attr.aria-valuemax]="resizeValueNow() !== null ? resizeValueMax() : null"
        class="group absolute inset-x-0 top-0 z-20 flex h-1.5 cursor-ns-resize items-center justify-center rounded-t focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-[var(--accent)]"
      >
        <span
          class="h-0.5 w-8 rounded-full bg-[var(--line-strong)] opacity-0 transition-opacity group-hover:opacity-100 group-focus-visible:opacity-100"
        ></span>
      </div>
      <div class="flex items-start gap-2 px-3 py-2.5">
        <app-attach-menu [disabled]="disabled()" (picked)="onPicked($event)" />
        <textarea
          #textarea
          data-testid="chat-input"
          cdkTextareaAutosize
          cdkAutosizeMinRows="2"
          cdkAutosizeMaxRows="8"
          cdkOverlayOrigin
          #overlayOrigin="cdkOverlayOrigin"
          aria-label="Compose message"
          class="block w-full min-w-0 resize-none border-0 bg-transparent p-0 text-[14px] leading-relaxed text-[var(--ink)] placeholder-[var(--ink-mute)] focus:outline-none disabled:cursor-not-allowed disabled:opacity-50"
          [placeholder]="effectivePlaceholder()"
          [attr.spellcheck]="proseAssist()"
          [attr.autocorrect]="proseAssist() ? 'on' : 'off'"
          [attr.writingsuggestions]="proseAssist()"
          [formControl]="text"
          (keydown.enter)="onEnter($event)"
          (input)="onInput($event)"
          (paste)="onPaste($event)"
        ></textarea>
      </div>
      <div
        class="mono flex flex-wrap items-center gap-x-3 gap-y-1 border-t border-[var(--line)] px-3 py-1.5 text-[11px] text-[var(--ink-mute)]"
      >
        <button
          type="button"
          data-testid="composer-plan-toggle"
          class="rounded border px-2 py-0.5 text-[10px] uppercase tracking-widest transition-colors"
          [class]="
            planMode()
              ? 'border-[var(--amber)] text-[var(--amber)] bg-[var(--amber)]/10'
              : 'border-[var(--line)] text-[var(--ink-mute)] hover:text-[var(--ink)]'
          "
          [attr.aria-pressed]="planMode()"
          [appTooltip]="
            planMode()
              ? 'Plan mode on — Claude will plan, not act'
              : 'Plan mode off — Claude will execute changes'
          "
          placement="top"
          (click)="togglePlanMode()"
        >
          {{ planMode() ? 'plan' : 'act' }}
        </button>
        <button
          type="button"
          data-testid="composer-slash"
          class="hover:text-[var(--ink)]"
          aria-label="Open skill menu"
          appTooltip="Open skill menu"
          placement="top"
          (click)="onSlashButtonClick()"
        >
          /<span class="hidden sm:inline"> skill</span>
        </button>
        @if (contextLabel()) {
          <span
            class="hidden text-[var(--ink-mute)] lg:inline"
            data-testid="composer-context"
            appTooltip="Maximum context window for this model"
            placement="top"
            >{{ contextLabel() }}</span
          >
        }
        <div class="ml-auto flex flex-shrink-0 items-center gap-3">
          <app-harness-selector
            [projectId]="projectId()"
            [harness]="harness()"
            [streaming]="streaming()"
            (harnessSelected)="harnessSelected.emit($event)"
          />
          <app-model-selector
            [projectId]="projectId()"
            [streaming]="streaming()"
            [modelError]="modelError()"
            [sessionModel]="model()"
            [pickedModel]="pickedModel()"
            [launchModel]="launchModel()"
            [sessionAwaited]="sessionAwaited()"
            [configurationName]="configurationName()"
            [ownChoices]="ownChoices()"
            [otherChoices]="otherChoices()"
            (modelSelected)="modelSelected.emit($event)"
            (pairSelected)="pairSelected.emit($event)"
            (effortSelected)="effortSelected.emit($event)"
          />
          @if (streaming()) {
            <button
              type="button"
              data-testid="chat-stop"
              aria-label="Stop"
              appTooltip="Stop"
              tooltipKbd="Esc"
              placement="top"
              class="rounded border border-red-500/50 bg-red-500/10 px-2.5 py-0.5 font-medium text-red-300 hover:bg-red-500/20"
              (click)="stopRequested.emit()"
            >
              stop
            </button>
          } @else {
            <button
              type="button"
              data-testid="chat-send"
              aria-label="Send"
              appTooltip="Send message"
              placement="top"
              class="rounded bg-[var(--accent)] px-2.5 py-0.5 font-medium text-[var(--on-accent)] hover:opacity-90 disabled:cursor-not-allowed disabled:opacity-40"
              [disabled]="!canSubmit()"
              (click)="submit()"
            >
              send &rarr;
            </button>
          }
        </div>
      </div>
    </div>
    <ng-template
      [cdkConnectedOverlayOrigin]="overlayOrigin"
      [cdkConnectedOverlayOpen]="slashOpen()"
      [cdkConnectedOverlayPositions]="slashOverlayPositions"
      [cdkConnectedOverlayHasBackdrop]="true"
      cdkConnectedOverlayBackdropClass="cdk-overlay-transparent-backdrop"
      [cdkConnectedOverlayWidth]="overlayWidth()"
      (backdropClick)="closeSlash()"
      (detach)="closeSlash()"
      (overlayKeydown)="onOverlayKeydown($event)"
      cdkConnectedOverlay
    >
      <app-slash-menu
        [open]="true"
        [query]="slashQuery()"
        [projectId]="chat.activeTabProject() ?? ''"
        (selected)="applySelection($event)"
        (closed)="closeSlash()"
      />
    </ng-template>
  `,
})
export class ComposerComponent implements AfterViewInit {
  @ViewChild('textarea', { static: true })
  private textareaRef!: ElementRef<HTMLTextAreaElement>;

  @ViewChild(CdkTextareaAutosize, { static: true })
  private autosize?: CdkTextareaAutosize;

  @ViewChild(CdkConnectedOverlay)
  private slashOverlay?: CdkConnectedOverlay;

  private resizeBaseHeight = 0;

  private resizeMaxHeight = 0;

  private manualResizeActive = false;

  private savedMaxHeight = '';

  protected readonly minResizePx = MIN_COMPOSER_HEIGHT_PX;

  readonly resizeValueNow = signal<number | null>(null);

  readonly resizeValueMax = signal<number>(0);

  readonly disabled = input(false);

  readonly streaming = input(false);

  readonly sendBlocked = input<() => boolean>(() => false);
  readonly holdsDraftOnSend = input<(attachmentCount: number) => boolean>(() => false);

  readonly queuedText = input('');

  readonly placeholder = input('message speedwave...');

  readonly model = input('');

  readonly pickedModel = input('');

  readonly launchModel = input<string | null>(null);

  readonly sessionAwaited = input(false);

  readonly projectId = input('');

  readonly modelError = input('');

  readonly contextLabel = input('');

  readonly transcriptName = input('');

  readonly draftText = input('');

  readonly returnedText = input('');

  /** Per-tab attachment state (`ChatSessionStore.composerAttachments`, SPEED-785) — never instance-held, so it survives a tab switch. */
  readonly attachmentDraft = input.required<ComposerAttachments>();

  readonly submitted = output<{
    payload: string;
    displayText: string;
    attachments: ChatAttachment[];
  }>();

  readonly queueRequested = output<string>();

  readonly queueCancelled = output<void>();

  readonly transcriptDetached = output<void>();

  readonly draftApplied = output<void>();

  readonly returnedTextHandled = output<void>();

  readonly stopRequested = output<void>();

  readonly modelSelected = output<ModelSelection>();

  readonly harnessSelected = output<string>();

  readonly pairSelected = output<ModelChoice>();

  readonly harness = input('');

  readonly configurationName = input('');

  readonly ownChoices = input<ModelChoice[]>([]);

  readonly otherChoices = input<ModelChoice[]>([]);

  readonly effortSelected = output<string>();

  readonly slashOpenChange = output<boolean>();

  readonly slashService = inject(SlashService);
  protected readonly chat = inject(ChatStateService);
  private readonly preprocessor = inject(ImagePreprocessorService);
  private readonly fileAttachments = inject(FileAttachmentService);
  private readonly injector = inject(Injector);

  readonly text = new FormControl<string>('', { nonNullable: true });

  readonly slashOpen = signal<boolean>(false);
  readonly slashQuery = signal<string>('');

  /** Restored/snapshotted by `ChatComponent` via {@link setPlanMode} across a tab switch or a nav-rail remount. */
  readonly planMode = signal<boolean>(false);

  readonly textValue = toSignal(this.text.valueChanges, { initialValue: '' });

  readonly proseAssist = computed<boolean>(
    () => !this.slashOpen() && !COMMAND_TEXT.test(this.textValue())
  );

  readonly slashOverlayPositions: ConnectedPosition[] = [
    {
      originX: 'start',
      originY: 'top',
      overlayX: 'start',
      overlayY: 'bottom',
      offsetY: -8,
    },
    {
      originX: 'start',
      originY: 'bottom',
      overlayX: 'start',
      overlayY: 'top',
      offsetY: 8,
    },
  ];

  /**
   * Width binding so the overlay matches the textarea width. A plain method, not a `computed()` —
   * it reads live DOM layout (`offsetWidth`), not a signal, and must re-run every CD cycle.
   */
  overlayWidth(): string {
    return this.textareaRef?.nativeElement
      ? `${this.textareaRef.nativeElement.offsetWidth}px`
      : 'auto';
  }

  private slashSuppressedByUser = false;

  /** Syncs the field with the `disabled` and `draftText` inputs and revokes removed attachment previews. */
  constructor() {
    effect(() => {
      const value = this.disabled();
      if (value) this.text.disable({ emitEvent: false });
      else this.text.enable({ emitEvent: false });
    });
    effect(() => {
      const draft = this.draftText();
      if (!draft) return;
      this.setText(draft);
      this.draftApplied.emit();
    });
    effect(() => {
      const returned = this.returnedText();
      if (!returned) return;
      afterNextRender(
        () => {
          this.takeBackReturnedText(returned, this.textValue());
          this.returnedTextHandled.emit();
        },
        { injector: this.injector }
      );
    });
  }

  /** Auto-focus the textarea on mount so the user can start typing immediately. */
  ngAfterViewInit(): void {
    this.focusInput();
  }

  /**
   * Focus the textarea. Public so the parent can re-focus after high-level
   * actions like "new conversation" that reset state and may steal focus.
   */
  focusInput(): void {
    this.restoreAutoSize();
    queueMicrotask(() => this.textareaRef?.nativeElement?.focus());
  }

  /**
   * Replaces the field content and puts the caret at the end, ready to edit.
   * @param value - the text to load.
   */
  setText(value: string): void {
    this.text.setValue(value);
    queueMicrotask(() => {
      const ta = this.textareaRef?.nativeElement;
      if (!ta) return;
      ta.focus();
      ta.setSelectionRange(value.length, value.length);
    });
  }

  private takeBackReturnedText(payload: string, typed: string): void {
    const planned = payload.startsWith(PLAN_MODE_PREFIX);
    const text = planned ? payload.slice(PLAN_MODE_PREFIX.length) : payload;
    if (typed.trim() === '') {
      this.setPlanMode(planned);
      this.setText(text);
      return;
    }
    if (planned) this.setPlanMode(true);
    this.setText(`${text}\n\n${typed}`);
  }

  /**
   * Freezes the current height, disables autosize, and lifts CDK's row cap so the
   * drag can exceed `cdkAutosizeMaxRows`. `enabled = false` runs `reset()` synchronously.
   */
  onResizeStart(): void {
    const ta = this.textareaRef.nativeElement;
    const computed = parseFloat(window.getComputedStyle(ta).height);
    this.resizeBaseHeight = Number.isFinite(computed) ? computed : ta.offsetHeight;
    this.resizeMaxHeight = Math.max(
      MIN_COMPOSER_HEIGHT_PX,
      Math.round(window.innerHeight * MAX_COMPOSER_HEIGHT_FRACTION)
    );
    if (!this.manualResizeActive) {
      this.manualResizeActive = true;
      this.savedMaxHeight = ta.style.maxHeight;
      if (this.autosize) this.autosize.enabled = false;
    }
    ta.style.maxHeight = 'none';
    ta.style.height = `${this.resizeBaseHeight}px`;
    this.resizeValueMax.set(this.resizeMaxHeight);
    this.resizeValueNow.set(this.resizeBaseHeight);
  }

  /**
   * Applies a clamped height for the current gesture and keeps the slash menu anchored.
   * @param deltaY - Signed px offset from the gesture start (positive grows the field).
   */
  onResizeBy(deltaY: number): void {
    const target = Math.min(
      this.resizeMaxHeight,
      Math.max(MIN_COMPOSER_HEIGHT_PX, this.resizeBaseHeight + deltaY)
    );
    this.textareaRef.nativeElement.style.height = `${target}px`;
    this.resizeValueNow.set(target);
    if (this.slashOpen()) this.slashOverlay?.overlayRef?.updatePosition();
  }

  /** Reposition once more at gesture end (drag may have finished outside a move event). */
  onResizeEnd(): void {
    if (this.slashOpen()) this.slashOverlay?.overlayRef?.updatePosition();
  }

  /** Double-click the handle to drop the manual height and return to automatic sizing. */
  onResizeReset(): void {
    this.restoreAutoSize();
    if (this.slashOpen()) this.slashOverlay?.overlayRef?.updatePosition();
  }

  private restoreAutoSize(): void {
    if (!this.manualResizeActive) return;
    this.manualResizeActive = false;
    const ta = this.textareaRef?.nativeElement;
    if (!ta) return;
    ta.style.height = '';
    ta.style.maxHeight = this.savedMaxHeight;
    this.resizeValueNow.set(null);
    this.resizeValueMax.set(0);
    if (this.autosize) this.autosize.enabled = true;
  }

  /** Whether the current draft can be submitted. */
  canSubmit(): boolean {
    if (this.disabled()) return false;
    const draft = this.attachmentDraft();
    if (draft.anyStaging()) return false;
    const text = this.textValue();
    const hasText = !isBlankOrSlashOnly(text);
    const hasAttachments = draft.records().length > 0;
    if (!hasText && !hasAttachments) return false;
    return !(hasAttachments && this.queuesSubmit());
  }

  /** Truncated preview of the queued slot (single-line, max 80 chars). */
  queuedPreview(): string {
    const t = this.queuedText().replace(/\s+/g, ' ').trim();
    return t.length <= 80 ? t : `${t.slice(0, 77)}…`;
  }

  /** Placeholder for the current send state. */
  effectivePlaceholder(): string {
    if (this.sendBlocked()()) return 'starting session... Enter queues your message';
    if (this.streaming()) return 'queue next message...';
    return this.placeholder();
  }

  /**
   * Handles Enter — Shift+Enter inserts newline, Enter alone submits.
   * @param event Native keydown event from the textarea.
   */
  onEnter(event: Event): void {
    if ((event as KeyboardEvent).shiftKey) return;
    if (this.slashOpen() && this.slashService.commands().length > 0) return;
    event.preventDefault();
    this.submit();
  }

  /** Submits or queues the draft. */
  submit(): void {
    if (!this.canSubmit()) return;
    const text = this.textValue().trim();
    const payload = this.planMode() ? `${PLAN_MODE_PREFIX}${text}` : text;
    const draft = this.attachmentDraft();
    const attachments = draft.ready();
    if (this.queuesSubmit()) {
      if (attachments.length > 0) return;
      this.queueRequested.emit(payload);
    } else {
      const holdsDraft = this.holdsDraftOnSend()(attachments.length);
      this.submitted.emit({ payload, displayText: text, attachments });
      if (holdsDraft) return;
    }
    this.text.reset('');
    this.restoreAutoSize();
    draft.clear();
    this.closeSlash();
  }

  private queuesSubmit(): boolean {
    return this.streaming() || this.sendBlocked()();
  }

  /**
   * preventDefault only when a file was captured, so text paste keeps working.
   * @param event - Native paste event.
   */
  onPaste(event: ClipboardEvent): void {
    if (this.disabled()) return;
    const items = partitionItems(event.clipboardData?.items);
    if (items.files.length === 0 && items.folders.length === 0) return;
    event.preventDefault();
    void this.ingest(items);
  }

  /**
   * Drop handler for `FileDropDirective`; every file type is accepted.
   * @param items - Files and directory names of the drop.
   */
  onDropped(items: DroppedItems): void {
    void this.ingest(items);
  }

  /**
   * Picked-files handler for the "+" menu (SPEED-74): attaches like a drop, then returns the caret to the
   * field without resetting a height the user dragged, as a drop or paste leaves it.
   * @param picked - Files the dialog returned and the menu's notices about refused ones.
   */
  onPicked(picked: PickedFiles): void {
    void this.ingest({ files: picked.files, folders: [] }, picked.notices);
    queueMicrotask(() => this.textareaRef?.nativeElement?.focus());
  }

  /**
   * Removes one attachment by id.
   * @param id - Attachment id from the view-model.
   */
  removeAttachment(id: string): void {
    this.attachmentDraft().remove(id);
  }

  readonly attachmentViewModels = computed<ReadonlyArray<AttachmentViewModel>>(() =>
    this.attachmentDraft()
      .records()
      .map((a) => ({
        id: a.id,
        filename: a.filename,
        kind: a.kind,
        previewUrl: a.previewUrl,
        sizeBytes: a.sizeBytes,
        staging: a.staged === null,
      }))
  );

  readonly submitBlockedReason = computed<string>(() => {
    if (this.disabled()) return '';
    const draft = this.attachmentDraft();
    if (draft.anyStaging()) return 'Preparing attachment…';
    if (draft.records().length === 0) return '';
    if (this.streaming()) return 'Wait for the response to finish before sending an attachment.';
    if (this.sendBlocked()()) return 'Wait for the session to start before sending an attachment.';
    return '';
  });

  private async ingest(
    { files, folders }: DroppedItems,
    notices: readonly string[] = []
  ): Promise<void> {
    const draft = this.attachmentDraft();
    draft.error.set('');
    if (folders.length > 0) {
      draft.reportError(`Folders cannot be attached: ${folders.join(', ')}`);
    }
    for (const notice of notices) draft.reportError(notice);
    if (files.length === 0) return;
    const project = this.chat.activeTabProject();
    if (!project) {
      draft.reportError('Select a project before attaching a file.');
      return;
    }

    const modelClass = this.modelClass();
    for (const file of files) {
      if (draft.isDisposed) return;
      if (isSupportedImageType(file.type)) {
        await draft.add(file, 'image', (f) => this.preprocessor.preprocess(f, modelClass, project));
      } else {
        await draft.add(file, 'file', (f, signal) =>
          this.fileAttachments.stage(f, project, signal)
        );
      }
    }
  }

  private modelClass(): ModelClass {
    const id = this.model();
    if (!id) return 'sonnet';
    if (id.includes('opus')) return 'opus';
    if (id.includes('haiku')) return 'haiku';
    return 'sonnet';
  }

  /** Toggles plan mode on/off. Persists across messages until toggled again. */
  togglePlanMode(): void {
    this.setPlanMode(!this.planMode());
  }

  /**
   * Sets plan mode to an explicit value (tab restore).
   * @param value - Plan mode flag to apply.
   */
  setPlanMode(value: boolean): void {
    this.planMode.set(value);
  }

  /**
   * Updates slash-menu visibility when the textarea content changes.
   * @param event Native input event whose target is the textarea.
   */
  onInput(event: Event): void {
    this.updateSlashState(event.target as HTMLTextAreaElement);
  }

  /**
   * Inserts a `/` at the current caret position and opens the slash menu.
   */
  onSlashButtonClick(): void {
    if (this.disabled()) return;
    this.slashSuppressedByUser = false;
    const ta = this.textareaRef.nativeElement;
    const start = ta.selectionStart ?? ta.value.length;
    const end = ta.selectionEnd ?? start;
    const before = ta.value.slice(0, start);
    const after = ta.value.slice(end);
    const insert = before.length === 0 || /\s$/.test(before) ? '/' : ' /';
    this.text.setValue(`${before}${insert}${after}`);
    const newPos = start + insert.length;
    queueMicrotask(() => {
      ta.focus();
      ta.setSelectionRange(newPos, newPos);
      this.updateSlashState(ta);
    });
  }

  /**
   * Replaces the `/query` token with the selected command name and closes the popover.
   * @param command Slash command chosen from the popover.
   */
  applySelection(command: SlashCommand): void {
    const ta = this.textareaRef.nativeElement;
    const caret = ta.selectionStart ?? ta.value.length;
    const prefix = ta.value.slice(0, caret);
    const suffix = ta.value.slice(caret);
    const match = SLASH_TRIGGER.exec(prefix);
    if (!match) {
      this.closeSlash();
      return;
    }
    const leading = match[1] ?? '';
    const replacement = `${leading}/${command.name} `;
    this.text.setValue(`${replacement}${suffix}`);
    queueMicrotask(() => {
      const newCaret = replacement.length;
      ta.focus();
      ta.setSelectionRange(newCaret, newCaret);
    });
    this.closeSlash();
  }

  /** Closes the popover, refocuses the textarea, and suppresses auto-reopen while the trigger matches. */
  closeSlash(): void {
    const ta = this.textareaRef?.nativeElement;
    if (ta) {
      const caret = ta.selectionStart ?? ta.value.length;
      const prefix = ta.value.slice(0, caret);
      if (SLASH_TRIGGER.test(prefix)) {
        this.slashSuppressedByUser = true;
      }
    }
    this.setSlashOpen(false);
    this.slashQuery.set('');
  }

  /**
   * Handle keystrokes inside the overlay; Esc closes the menu without propagating.
   * @param event Keyboard event raised by the CDK overlay.
   */
  onOverlayKeydown(event: KeyboardEvent): void {
    if (event.key === 'Escape') {
      event.preventDefault();
      event.stopPropagation();
      this.closeSlash();
    }
  }

  private setSlashOpen(open: boolean): void {
    if (this.slashOpen() === open) return;
    this.slashOpen.set(open);
    this.slashOpenChange.emit(open);
  }

  private updateSlashState(el: HTMLTextAreaElement): void {
    const caret = el.selectionStart ?? el.value.length;
    const prefix = el.value.slice(0, caret);
    const match = SLASH_TRIGGER.exec(prefix);
    if (match) {
      if (this.slashSuppressedByUser) {
        this.slashQuery.set(match[2] ?? '');
        return;
      }
      this.slashQuery.set(match[2] ?? '');
      if (!this.slashOpen()) {
        this.setSlashOpen(true);
        const project = this.chat.activeTabProject();
        if (project && this.slashService.commands().length === 0) {
          void this.slashService.refresh(project);
        }
      }
    } else {
      this.slashSuppressedByUser = false;
      if (this.slashOpen()) {
        this.setSlashOpen(false);
        this.slashQuery.set('');
      }
    }
  }
}

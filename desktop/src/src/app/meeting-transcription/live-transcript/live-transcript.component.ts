import {
  ChangeDetectionStrategy,
  Component,
  ElementRef,
  Injector,
  afterNextRender,
  DestroyRef,
  computed,
  effect,
  inject,
  input,
  output,
  signal,
  untracked,
  viewChild,
} from '@angular/core';
import { NgTemplateOutlet } from '@angular/common';
import { Router } from '@angular/router';
import { Clipboard } from '@angular/cdk/clipboard';
import { Dialog } from '@angular/cdk/dialog';

import { TooltipDirective } from '../../shared/tooltip.directive';
import { IconComponent } from '../../shared/icon.component';
import { ChatStateService, NEW_CONVERSATION_STREAMING } from '../../services/chat-state.service';
import { TranscriptionService, type SendTarget } from '../../services/transcription.service';
import { TranscriptPromptsService } from '../../services/transcript-prompts.service';
import {
  RecordingPlaybackService,
  type PlaybackRequest,
} from '../../services/recording-playback.service';
import {
  RECORDING_UNAVAILABLE,
  effectiveSegments,
  type Segment,
  type TranscriptPrompt,
  type TranscriptSession,
  type TranscriptStatus,
} from '../../models/transcript';
import { formatBytes } from '../../shared/format-bytes';
import {
  SpeakerLegendComponent,
  type NameRequest,
} from '../speaker-legend/speaker-legend.component';
import { SpeakerMarkComponent } from '../speaker-mark/speaker-mark.component';
import { PlaybackBarComponent, type PlaybackSpeaker } from '../playback-bar/playback-bar.component';
import { SpeakerNameDialogComponent } from '../speaker-name-dialog/speaker-name-dialog.component';
import { openPromptPicker } from '../prompt-picker/prompt-picker.component';
import { TRANSCRIPT_PROMPTS_FRAGMENT } from '../transcript-prompts';
import {
  nameChangeNote,
  normalizeSpeakerName,
  samePerson,
  numberLabel,
  sameSpeakerName,
  speakerActionLabel,
  speakerCountLine,
  speakerOfId,
  speakersOf,
  type Speaker,
} from '../speaker-names';
import {
  formatDuration,
  formatRecordingDate,
  STATE_LABEL,
  recordingName,
  shownTranscriptQuality,
  transcriptQuality,
  LANGUAGE_NAME,
} from '../recording-format';

/** Tooltip on "Attach to new chat". */
const NEW_CHAT_TOOLTIP =
  'Opens a new chat with the transcript attached and a prompt you can edit. Nothing is sent until you press Send.';
/** Hint under "Attach to current chat" in the attach menu. */
const CURRENT_CHAT_HINT = 'Keeps the open conversation. Nothing is sent until you press Send.';
/** Tooltip on Transcribe. */
const TRANSCRIBE_TOOLTIP = 'Runs the transcription on the recorded audio.';
/** Tooltip on Later while the transcription runs. */
const LATER_RUNNING_TOOLTIP =
  'Stops the transcription so it does not slow this computer down. The audio is kept; Transcribe starts it again from the beginning.';
/** Tooltip on Later while the transcription waits in the queue. */
const LATER_QUEUED_TOOLTIP =
  'Takes this recording out of the queue. The audio is kept; Transcribe it when you are ready.';
/** Classes of the accent (primary) half of the attach button. */
const PRIMARY_BTN = 'bg-[var(--accent)] text-[var(--on-accent)] hover:opacity-90';
/** Classes of the attach button when Transcribe is the primary action. */
const SECONDARY_BTN =
  'bg-[var(--bg-2)] text-[var(--ink)] ring-1 ring-inset ring-[var(--line-strong)] hover:bg-[var(--bg-3)]';
/** Tooltip on Export. */
const EXPORT_TOOLTIP = 'Saves the transcript as Markdown.';
/** How long the "Copied" confirmation stays. */
const COPIED_FEEDBACK_MS = 2000;
const DECODE_START_PROGRESS = 0.05;
const DECODE_DONE_PROGRESS = 0.6;
const DIARIZE_START_PROGRESS = 0.62;
const DIARIZE_DONE_PROGRESS = 0.85;
const ETA_PACE_WINDOW_MS = 120_000;
const ETA_MIN_PACE_SPAN_MS = 30_000;
const ETA_MIN_MOVED = 0.05;
const ETA_MIN_ELAPSED_MS = 5000;
const SAMPLE_MAX_SECS = 8;

/**
 * Seconds → `MM:SS`. Segment timestamps are serde `Duration` `{secs,nanos}`; the caller passes
 * `.secs`, so sub-second precision isn't shown.
 * @param secs - whole seconds since the recording started
 */
function fmtTs(secs: number): string {
  return `${String(Math.floor(secs / 60)).padStart(2, '0')}:${String(secs % 60).padStart(2, '0')}`;
}

/**
 * Chronological comparator on segment start times.
 * @param a - left segment
 * @param b - right segment
 */
function bySegmentStart(a: Segment, b: Segment): number {
  return a.start.secs - b.start.secs || a.start.nanos - b.start.nanos;
}

function toSecs(d: Segment['start']): number {
  return d.secs + d.nanos / 1e9;
}

/** A timestamped transcript line, for rendering. */
interface TranscriptLine {
  startLabel: string;
  startSecs: number;
  endSecs: number;
  source: Segment['source'];
  /** 'You', 'Meeting', the speaker's name or 'Speaker N' when diarized; else null. */
  speaker: string | null;
  /** The diarized speaker of the line, null for any other line. */
  diarized: Omit<Speaker, 'lines'> | null;
  text: string;
}

/** Where the name dialog is open: under a transcript line, or under the speaker legend. */
interface NamingTarget {
  speaker: number;
  at: number | 'legend';
  /** The element focus returns to when the dialog closes. */
  trigger: HTMLElement | null;
}

const MICROPHONE_ONLY_NO_LABELS =
  'Speaker labels are not available for a microphone-only recording.';

function speakerOf(
  seg: Segment,
  names: Record<string, string>,
  speakers: Map<number, Speaker>
): Pick<TranscriptLine, 'speaker' | 'diarized'> {
  if (seg.source === 'mic') return { speaker: 'You', diarized: null };
  const n = seg.speaker_id;
  if (n != null && n >= 1) {
    const diarized = speakers.get(n) ?? speakerOfId(n, names);
    return { speaker: diarized.label, diarized };
  }
  if (seg.source === 'system') return { speaker: 'Meeting', diarized: null };
  return { speaker: null, diarized: null };
}

function sampleRank(a: TranscriptLine, b: TranscriptLine): number {
  const byText = a.text.trim().length - b.text.trim().length;
  return byText !== 0 ? byText : a.endSecs - a.startSecs - (b.endSecs - b.startSecs);
}

/** The quality line under the title: its words and colour. */
interface QualityLine {
  text: string;
  cls: string;
}

/** Which of the pane's menus is open. */
type OpenMenu = 'chat' | 'more' | null;

interface ProgressSample {
  at: number;
  progress: number;
}

interface ProgressTrack {
  sessionId: string;
  samples: ProgressSample[];
}

/**
 * Transcript pane (right): the open recording's name (renamable), how and with which model its
 * transcript was made, the progress with a time estimate and Later (puts the transcription off),
 * one row of actions (attach to a chat, Copy, Export, and a menu with Transcribe again, Show audio
 * file, Continue recording and Delete), and the transcript itself. Errors go to the parent.
 */
@Component({
  selector: 'app-live-transcript',
  standalone: true,
  imports: [
    NgTemplateOutlet,
    TooltipDirective,
    IconComponent,
    SpeakerLegendComponent,
    SpeakerMarkComponent,
    SpeakerNameDialogComponent,
    PlaybackBarComponent,
  ],
  changeDetection: ChangeDetectionStrategy.OnPush,
  host: {
    class: 'flex min-h-0 flex-1 flex-col',
    '(document:click)': 'onDocumentClick($event)',
    '(document:keydown.escape)': 'onEscape($event)',
  },
  template: `
    <section class="flex h-full min-h-0 flex-col" data-testid="live-transcript">
      <p class="sr-only" aria-live="polite" data-testid="status-announcement">
        {{ announcement() }}
      </p>

      @if (session(); as s) {
        <header
          class="border-b border-[var(--line)] px-8 pb-3.5 pt-4"
          data-testid="transcript-header"
        >
          @if (renaming()) {
            <div class="-mx-1.5">
              <input
                #titleInput
                type="text"
                maxlength="120"
                class="h-8 w-full max-w-xl rounded border border-[var(--accent)] bg-[var(--bg-2)] px-1.5 text-[17px] font-semibold leading-8 text-[var(--ink)] outline-none placeholder:font-normal placeholder:text-[var(--ink-mute)]"
                aria-label="Recording name"
                aria-describedby="title-input-hint"
                data-testid="title-input"
                [value]="s.title ?? ''"
                [placeholder]="defaultName()"
                (keydown.enter)="saveTitle($any($event.target).value, true)"
                (keydown.escape)="cancelRename()"
                (blur)="saveTitle($any($event.target).value)"
              />
              <p id="title-input-hint" class="mt-0.5 px-1.5 text-[10px] text-[var(--ink-mute)]">
                Enter to save · Esc to cancel · leave empty to use the start time
              </p>
            </div>
          } @else {
            <h2 class="-mx-1.5 min-w-0">
              <button
                #renameBtn
                type="button"
                class="group flex h-8 max-w-full items-center gap-2 rounded px-1.5 text-left hover:bg-[var(--bg-2)] focus-visible:bg-[var(--bg-2)] focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-[var(--accent)]"
                data-testid="rename-btn"
                [attr.aria-label]="'Rename recording: ' + name()"
                [appTooltip]="'Rename'"
                placement="bottom"
                (click)="startRename()"
              >
                <span
                  class="truncate text-[17px] font-semibold text-[var(--ink)]"
                  data-testid="transcript-title"
                  >{{ name() }}</span
                >
                <app-icon
                  name="pencil"
                  class="h-3.5 w-3.5 text-[var(--ink-mute)] opacity-60 group-hover:text-[var(--ink)] group-hover:opacity-100 group-focus-visible:opacity-100"
                />
              </button>
            </h2>
          }
          <div
            class="mt-1 flex flex-wrap items-center gap-x-2 gap-y-0.5 text-[12px] text-[var(--ink-mute)]"
            data-testid="transcript-meta"
          >
            <span>{{ meta() }}</span>
            @if (quality(); as q) {
              <span aria-hidden="true">·</span>
              <span
                class="inline-flex items-center gap-1.5"
                [class]="q.cls"
                data-testid="transcript-quality"
              >
                <span class="h-1.5 w-1.5 rounded-full bg-current" aria-hidden="true"></span>
                {{ q.text }}
                @if (eta()) {
                  <span data-testid="finalize-eta">· {{ eta() }}</span>
                }
              </span>
            }
          </div>

          @if (status() === 'finalizing') {
            <div class="mt-2 flex max-w-xl items-center gap-3">
              <div
                class="h-1 min-w-0 flex-1 overflow-hidden rounded bg-[var(--bg-2)]"
                data-testid="finalize-bar"
                role="progressbar"
                [attr.aria-label]="quality()?.text ?? 'Transcribing'"
                aria-valuemin="0"
                aria-valuemax="100"
                [attr.aria-valuenow]="finalizePct()"
              >
                <div class="h-full bg-[var(--amber)]" [style.width.%]="finalizePct()"></div>
              </div>
              <span [appTooltip]="laterTooltip()" placement="bottom">
                <button
                  type="button"
                  class="mono shrink-0 whitespace-nowrap rounded border border-[var(--line-strong)] bg-[var(--bg-2)] px-2 py-0.5 text-[11px] text-[var(--ink)] hover:bg-[var(--bg-3)] disabled:opacity-40"
                  data-testid="later-btn"
                  [attr.aria-label]="'Transcribe later. ' + laterTooltip()"
                  [disabled]="working()"
                  (click)="postpone()"
                >
                  Later
                </button>
              </span>
            </div>
          }

          @if (smallerModel(); as kind) {
            <div
              class="mt-3 flex max-w-3xl items-center justify-between gap-3 rounded-md border border-[var(--amber)]/40 bg-[var(--amber-soft)] px-3 py-2 text-[12.5px] leading-relaxed text-[var(--ink)]"
              data-testid="smaller-model-banner"
            >
              <span>
                @if (kind === 'live') {
                  This is the live text from the recording, made with a smaller model. Expect more
                  mistakes.
                } @else {
                  This transcript was made with the smaller model because the high-quality one was
                  not downloaded. Expect more mistakes.
                }
              </span>
              @if (bestModelReady()) {
                <button
                  type="button"
                  class="mono shrink-0 rounded border border-[var(--line-strong)] bg-[var(--bg-2)] px-2 py-1 text-[11px] text-[var(--ink)] hover:bg-[var(--bg-3)] disabled:opacity-40"
                  data-testid="banner-transcribe"
                  [disabled]="working()"
                  (click)="transcribe()"
                >
                  {{ kind === 'live' ? 'Transcribe' : 'Transcribe again' }}
                </button>
              } @else {
                <button
                  type="button"
                  class="mono shrink-0 rounded border border-[var(--line-strong)] bg-[var(--bg-2)] px-2 py-1 text-[11px] text-[var(--ink)] hover:bg-[var(--bg-3)] disabled:opacity-40"
                  data-testid="download-best-model"
                  [disabled]="downloadBusy()"
                  (click)="downloadBestModel()"
                >
                  {{ downloadLabel() }}
                </button>
              }
            </div>
          }

          @if (failureReason(); as reason) {
            <p class="mt-2 text-[12px] text-[var(--red)]" data-testid="failure-reason">
              Transcription failed: {{ reason }}
            </p>
          }

          @if (showActions()) {
            <div class="mt-3 flex flex-wrap items-center gap-2 text-[12px]" data-menu-root>
              @if (needsTranscription()) {
                <span [appTooltip]="transcribeTooltip" placement="bottom">
                  <button
                    type="button"
                    class="mono rounded bg-[var(--accent)] px-3 py-1.5 font-semibold text-[var(--on-accent)] hover:opacity-90 disabled:opacity-40"
                    data-testid="transcribe-btn"
                    [disabled]="working()"
                    (click)="transcribe()"
                  >
                    Transcribe
                  </button>
                </span>
              }
              <span class="relative inline-flex">
                <span [appTooltip]="sendBlockedReason() || newChatTooltip" placement="bottom">
                  <button
                    #sendBtn
                    type="button"
                    class="mono rounded-l px-3 py-1.5 font-semibold disabled:pointer-events-none disabled:opacity-40"
                    [class]="needsTranscription() ? secondaryBtn : primaryBtn"
                    data-testid="send-to-chat-btn"
                    [attr.aria-label]="ariaLabel(attachLabel(), sendBlockedReason())"
                    [disabled]="sending() || sendBlockedReason() !== ''"
                    (click)="stageForChat()"
                  >
                    {{ sending() ? 'Opening…' : attachLabel() }}
                  </button>
                </span>
                <button
                  #chatMenuBtn
                  type="button"
                  class="rounded-r border-l border-black/25 px-1.5 py-1.5"
                  [class]="needsTranscription() ? secondaryBtn : primaryBtn"
                  aria-label="More ways to attach"
                  aria-haspopup="menu"
                  data-testid="chat-menu-btn"
                  [attr.aria-expanded]="openMenu() === 'chat'"
                  (click)="toggleMenu('chat')"
                  (keydown)="onChatMenuButtonKeydown($event)"
                >
                  <app-icon name="chevron-down" class="h-3 w-3" />
                </button>
                @if (openMenu() === 'chat') {
                  <div
                    class="absolute left-0 top-full z-20 mt-1 min-w-[15rem] rounded-lg border border-[var(--line-strong)] bg-[var(--bg-2)] p-1 shadow-xl"
                    role="menu"
                    tabindex="-1"
                    data-testid="chat-menu"
                    (keydown)="onChatMenuKeydown($event)"
                  >
                    <button
                      type="button"
                      role="menuitem"
                      class="flex w-full flex-col items-start rounded px-2.5 py-1.5 text-left text-[12.5px] text-[var(--ink)] hover:bg-[var(--bg-3)] disabled:opacity-40"
                      data-testid="append-to-chat-btn"
                      [attr.aria-label]="ariaLabel('Attach to current chat', appendBlockedReason())"
                      [disabled]="sending() || appendBlockedReason() !== ''"
                      (click)="stageForChat('current-chat')"
                    >
                      Attach to current chat
                      <span class="text-[11px] text-[var(--ink-mute)]">{{
                        appendBlockedReason() || currentChatHint
                      }}</span>
                    </button>
                    <div class="my-1 border-t border-[var(--line)]" role="separator"></div>
                    <button
                      type="button"
                      role="menuitem"
                      class="flex w-full items-start rounded px-2.5 py-1.5 text-left text-[12.5px] text-[var(--ink)] hover:bg-[var(--bg-3)]"
                      data-testid="manage-prompts-btn"
                      (click)="managePrompts()"
                    >
                      Manage prompts...
                    </button>
                  </div>
                }
              </span>
              <button
                type="button"
                class="mono rounded border border-[var(--line-strong)] bg-[var(--bg-2)] px-3 py-1.5 text-[var(--ink)] hover:bg-[var(--bg-3)] disabled:opacity-40"
                data-testid="copy-btn"
                [attr.aria-label]="copied() ? 'Copied to clipboard' : 'Copy transcript'"
                [disabled]="!hasTranscript()"
                (click)="copyMarkdown()"
              >
                {{ copied() ? 'Copied' : 'Copy' }}
              </button>
              <span [appTooltip]="exportTooltip" placement="bottom">
                <button
                  type="button"
                  class="mono rounded border border-[var(--line-strong)] bg-[var(--bg-2)] px-3 py-1.5 text-[var(--ink)] hover:bg-[var(--bg-3)] disabled:opacity-40"
                  data-testid="export-btn"
                  [disabled]="working() || !hasTranscript()"
                  (click)="exportMarkdown()"
                >
                  Export
                </button>
              </span>
              <span class="relative inline-flex">
                <button
                  type="button"
                  class="rounded px-2 py-1.5 text-[var(--ink-dim)] hover:bg-[var(--bg-2)] hover:text-[var(--ink)]"
                  [class.ring-1]="openMenu() === 'more'"
                  [class.ring-[var(--accent)]]="openMenu() === 'more'"
                  aria-label="More actions"
                  aria-haspopup="menu"
                  data-testid="more-btn"
                  [attr.aria-expanded]="openMenu() === 'more'"
                  (click)="toggleMenu('more')"
                >
                  <app-icon name="more-horizontal" class="h-4 w-4" />
                </button>
                @if (openMenu() === 'more') {
                  <div
                    class="absolute left-0 top-full z-20 mt-1 w-64 rounded-lg border border-[var(--line-strong)] bg-[var(--bg-2)] p-1 text-[12.5px] shadow-xl"
                    role="menu"
                    data-testid="more-menu"
                  >
                    @if (hasTranscript()) {
                      <button
                        type="button"
                        role="menuitem"
                        class="flex w-full flex-col rounded px-2.5 py-1.5 text-left text-[var(--ink)] hover:bg-[var(--bg-3)] disabled:opacity-40"
                        data-testid="retranscribe-item"
                        [disabled]="working()"
                        (click)="transcribe()"
                      >
                        Transcribe again
                        <span class="text-[11px] text-[var(--ink-mute)]">{{
                          retranscribeHint()
                        }}</span>
                      </button>
                    }
                    <button
                      type="button"
                      role="menuitem"
                      class="flex w-full items-center rounded px-2.5 py-1.5 text-left text-[var(--ink)] hover:bg-[var(--bg-3)]"
                      data-testid="reveal-btn"
                      (click)="revealAudio()"
                    >
                      Show audio file
                    </button>
                    @if (canContinue()) {
                      <button
                        type="button"
                        role="menuitem"
                        class="flex w-full flex-col rounded px-2.5 py-1.5 text-left text-[var(--ink)] hover:bg-[var(--bg-3)]"
                        data-testid="resume-item"
                        (click)="continueRecording()"
                      >
                        Continue recording
                        <span class="text-[11px] text-[var(--ink-mute)]"
                          >Adds a new part to this recording</span
                        >
                      </button>
                    }
                    @if (status() !== 'finalizing') {
                      <div class="my-1 h-px bg-[var(--line)]" role="separator"></div>
                      <button
                        type="button"
                        role="menuitem"
                        class="flex w-full items-center justify-between gap-4 rounded px-2.5 py-1.5 text-left text-[var(--red)] hover:bg-[var(--bg-3)]"
                        data-testid="delete-item"
                        (click)="askDelete()"
                      >
                        Delete recording…
                        <span class="text-[11px] text-[var(--ink-mute)]">{{ sizeLine() }}</span>
                      </button>
                    }
                  </div>
                }
              </span>
              <span class="text-[11.5px] text-[var(--ink-mute)]" data-testid="chat-privacy-note">{{
                sendBlockedReason() || 'Nothing is sent until you press Send.'
              }}</span>
            </div>
          }

          @if (speakers().length > 0) {
            <app-speaker-legend
              [speakers]="speakers()"
              [highlighted]="highlightedIds()"
              [canReapply]="canReapplyNames()"
              [editable]="canName()"
              (name)="openNaming($event, 'legend')"
              (hover)="hoveredSpeaker.set($event)"
              (reapply)="reapplyNames($event)"
            />
            @if (naming()?.at === 'legend') {
              <ng-container *ngTemplateOutlet="nameDialog" />
            }
          }

          @if (missingAudio()) {
            <p
              class="mt-2.5 flex items-center gap-1.5 text-[11.5px] text-[var(--ink-mute)]"
              data-testid="recording-missing"
            >
              <app-icon name="alert-triangle" class="h-3 w-3 shrink-0" />
              {{ recordingUnavailable }}
            </p>
          }

          @if (confirmingDelete()) {
            <div
              class="mt-3 max-w-xl rounded-md border border-[var(--red)]/40 bg-[var(--red-soft)] p-3 text-[12.5px]"
              role="alertdialog"
              aria-label="Confirm deleting the recording"
              data-testid="delete-confirm"
            >
              <p class="text-[var(--ink)]">
                Delete "{{ name() }}"{{ sizeLine() ? ' (' + sizeLine() + ')' : '' }}?
              </p>
              <p class="mt-1 text-[11.5px] text-[var(--ink-mute)]">
                The audio and the transcript are removed from this machine. This cannot be undone.
              </p>
              <div class="mt-2 flex gap-2">
                <button
                  type="button"
                  class="mono rounded border border-[var(--red)]/40 px-2.5 py-1 text-[11.5px] text-[var(--red)] hover:bg-[var(--red-soft)] disabled:opacity-40"
                  data-testid="delete-yes"
                  [disabled]="working()"
                  (click)="remove()"
                >
                  Delete
                </button>
                <button
                  type="button"
                  class="mono rounded border border-[var(--line)] px-2.5 py-1 text-[11.5px] text-[var(--ink-mute)] hover:text-[var(--ink)]"
                  data-testid="delete-no"
                  (click)="confirmingDelete.set(false)"
                >
                  Cancel
                </button>
              </div>
            </div>
          }
        </header>
      }

      <div
        #body
        class="min-h-0 flex-1 overflow-y-auto px-8 py-5"
        data-testid="transcript-body"
        (scroll)="onBodyScroll()"
      >
        <div class="max-w-[72ch]">
          @if (emptyText(); as empty) {
            <p
              class="text-[13px] leading-relaxed text-[var(--ink-mute)]"
              data-testid="transcript-empty"
            >
              {{ empty }}
            </p>
          }
          @for (line of lines(); track $index) {
            <div
              class="group/line -mx-2 mb-2.5 rounded px-2 py-0.5"
              data-testid="transcript-line"
              [class.bg-[var(--accent-soft)]]="playingLine() === $index"
              [class.bg-[var(--bg-1)]]="
                playingLine() !== $index &&
                line.diarized !== null &&
                highlightedIds().includes(line.diarized.id)
              "
              [attr.aria-current]="playingLine() === $index ? 'true' : null"
            >
              <div class="mb-0.5 flex items-center gap-1.5 text-[11px] tabular-nums">
                @if (canName()) {
                  <span
                    class="-ml-1 inline-flex"
                    [appTooltip]="lineAvailable(line) ? '' : recordingUnavailable"
                  >
                    <button
                      type="button"
                      class="inline-flex h-6 min-w-6 items-center gap-1 rounded px-1 text-[var(--ink-mute)] hover:bg-[var(--bg-2)] hover:text-[var(--ink)] focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-[var(--accent)] disabled:cursor-default disabled:hover:bg-transparent disabled:hover:text-[var(--ink-mute)]"
                      data-testid="line-play"
                      [disabled]="!lineAvailable(line)"
                      [attr.aria-label]="
                        playingLine() === $index && playbackState() === 'playing'
                          ? 'Pause'
                          : 'Play from ' + line.startLabel
                      "
                      (click)="togglePlay(line, $index)"
                    >
                      <app-icon
                        [name]="
                          playingLine() === $index && playbackState() !== 'paused'
                            ? 'pause'
                            : 'play'
                        "
                        class="h-2.5 w-2.5"
                        [class.opacity-0]="playingLine() !== $index || !lineAvailable(line)"
                        [class.group-hover/line:opacity-100]="lineAvailable(line)"
                        [class.group-focus-within/line:opacity-100]="lineAvailable(line)"
                      />
                      {{ line.startLabel }}
                    </button>
                  </span>
                } @else {
                  <span class="text-[var(--ink-mute)]">{{ line.startLabel }}</span>
                }
                @if (line.diarized; as sp) {
                  @if (canName()) {
                    <button
                      type="button"
                      class="group inline-flex min-w-0 max-w-[16rem] items-center gap-1 rounded bg-[var(--bg-2)] px-1 font-medium hover:bg-[var(--bg-3)] focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-[var(--accent)]"
                      data-testid="line-speaker"
                      [class.text-[var(--ink)]]="sp.name !== null"
                      [class.text-[var(--ink-dim)]]="sp.name === null"
                      [attr.aria-label]="nameLabel(sp.id)"
                      (click)="
                        openNaming({ id: sp.id, trigger: $any($event.currentTarget) }, $index)
                      "
                      (mouseenter)="hoveredSpeaker.set(sp.id)"
                      (mouseleave)="hoveredSpeaker.set(null)"
                      (focus)="hoveredSpeaker.set(sp.id)"
                      (blur)="hoveredSpeaker.set(null)"
                    >
                      <app-speaker-mark [speaker]="sp" />
                      <span class="truncate">{{ line.speaker }}</span>
                      @if (sp.sharesName) {
                        <span class="mono shrink-0 text-[10px] text-[var(--ink-mute)]"
                          >#{{ sp.id }}</span
                        >
                      }
                      <app-icon
                        name="pencil"
                        class="h-2.5 w-2.5 shrink-0 text-[var(--ink-mute)] group-hover:opacity-100 group-focus-visible:opacity-100"
                        [class.opacity-60]="sp.name === null"
                        [class.opacity-0]="sp.name !== null"
                      />
                    </button>
                  } @else {
                    <span
                      class="inline-flex min-w-0 max-w-[16rem] items-center gap-1 rounded bg-[var(--bg-2)] px-1 font-medium text-[var(--ink-dim)]"
                      data-testid="line-speaker"
                    >
                      <app-speaker-mark [speaker]="sp" />
                      <span class="truncate">{{ line.speaker }}</span>
                      @if (sp.sharesName) {
                        <span class="mono shrink-0 text-[10px] text-[var(--ink-mute)]"
                          >#{{ sp.id }}</span
                        >
                      }
                    </span>
                  }
                } @else if (line.speaker) {
                  <span
                    class="inline-flex items-center gap-1 rounded bg-[var(--bg-2)] px-1 font-medium text-[var(--ink-dim)]"
                    data-testid="line-speaker"
                    >{{ line.speaker }}</span
                  >
                }
              </div>
              <p class="text-[14px] leading-relaxed text-[var(--ink)]">{{ line.text }}</p>
              @if (naming()?.at === $index) {
                <div class="mb-1 mt-2">
                  <ng-container *ngTemplateOutlet="nameDialog" />
                </div>
              }
            </div>
          }
          @if (draft()) {
            <p
              class="mb-2 whitespace-pre-line text-[14px] italic leading-relaxed text-[var(--ink-mute)]"
              data-testid="live-draft"
            >
              {{ draft() }}
            </p>
          }
        </div>
      </div>
      <app-playback-bar
        [who]="playingWho()"
        [nameable]="canName()"
        (name)="nameFromBar($event)"
        (failed)="errorOccurred.emit($event)"
      />
    </section>

    <ng-template #nameDialog>
      @if (namingSpeaker(); as target) {
        <app-speaker-name-dialog
          [heading]="'Name for ' + numberLabel(target.id)"
          [initial]="target.name ?? ''"
          placeholder="Type a name"
          [suggestions]="nameSuggestions()"
          [hint]="
            'Enter saves · Esc cancels · empty ' +
            (target.name ? 'goes back to' : 'keeps') +
            ' ' +
            numberLabel(target.id)
          "
          [describe]="describeName()"
          [canSample]="canSample()"
          [samplePlaying]="samplingSpeaker() === target.id"
          (saved)="saveSpeakerName($event)"
          (cancelled)="closeNaming()"
          (sample)="toggleSample(target.id)"
        />
      }
    </ng-template>
  `,
})
export class LiveTranscriptComponent {
  /** The session to render. The parent passes the service's active signal. */
  readonly session = input<TranscriptSession | null>(null);
  /** Forwards errors to the parent banner, the one place errors render. */
  readonly errorOccurred = output<string>();

  /** `true` while the staging call is in flight. */
  readonly sending = signal(false);
  /** `true` while a transcribe or export call runs. */
  readonly working = signal(false);
  /** Whether the title is being edited. */
  readonly renaming = signal(false);
  /** Shows "Copied" for a moment after a copy. */
  readonly copied = signal(false);
  /** The menu that is open, if any. */
  readonly openMenu = signal<OpenMenu>(null);
  /** Whether the delete confirmation is showing. */
  readonly confirmingDelete = signal(false);
  /** Where the speaker name dialog is open, if it is. */
  readonly naming = signal<NamingTarget | null>(null);
  /** The speaker under the pointer or focus in the legend or on a line label. */
  readonly hoveredSpeaker = signal<number | null>(null);

  protected readonly newChatTooltip = NEW_CHAT_TOOLTIP;
  protected readonly currentChatHint = CURRENT_CHAT_HINT;
  protected readonly transcribeTooltip = TRANSCRIBE_TOOLTIP;
  protected readonly exportTooltip = EXPORT_TOOLTIP;
  protected readonly primaryBtn = PRIMARY_BTN;
  protected readonly secondaryBtn = SECONDARY_BTN;
  protected readonly numberLabel = numberLabel;

  private readonly transcription = inject(TranscriptionService);
  private readonly chat = inject(ChatStateService);
  private readonly router = inject(Router);
  private readonly injector = inject(Injector);
  private readonly clipboard = inject(Clipboard);
  private readonly playback = inject(RecordingPlaybackService);
  private readonly prompts = inject(TranscriptPromptsService);
  private readonly dialog = inject(Dialog);
  private readonly host = inject<ElementRef<HTMLElement>>(ElementRef);
  private readonly sendBtn = viewChild<ElementRef<HTMLElement>>('sendBtn');
  private readonly chatMenuBtn = viewChild<ElementRef<HTMLElement>>('chatMenuBtn');

  protected readonly recordingUnavailable = RECORDING_UNAVAILABLE;

  private readonly speakerAttribution = this.transcription.speakerAttribution();

  /** Effective segments: `final_segments` if the offline pass ran, else live. */
  private readonly segments = computed<Segment[]>(() => {
    const s = this.session();
    return s ? effectiveSegments(s) : [];
  });

  /**
   * Segments as timestamped lines, chronological — per-channel decode cycles
   * can append a mic segment after a later system one (or vice versa).
   */
  readonly lines = computed<TranscriptLine[]>(() => {
    const names = this.namedSpeakers();
    const speakers = new Map(this.speakers().map((s) => [s.id, s]));
    const ordered = [...this.segments()].sort(bySegmentStart);
    return ordered.map((seg) => ({
      startLabel: fmtTs(seg.start.secs),
      startSecs: toSecs(seg.start),
      endSecs: toSecs(seg.end),
      source: seg.source ?? null,
      ...speakerOf(seg, names, speakers),
      text: seg.text.trim(),
    }));
  });

  private readonly namedSpeakers = computed(() => this.session()?.named_speakers ?? {});

  /** The diarized speakers of the transcript, person by person, the most lines first. */
  readonly speakers = computed<Speaker[]>(() =>
    this.session()?.models_used.diarization ? speakersOf(this.segments(), this.namedSpeakers()) : []
  );

  /** Whether the speakers can be named: once the transcription is over, as the backend requires. */
  readonly canName = computed(() => ['done', 'postponed', 'failed'].includes(this.status()));

  readonly playableSecs = signal<number | null>(null);

  private readonly playingHere = computed(() => {
    const now = this.playback.current();
    return now && now.sessionId === this.sessionId() ? now : null;
  });

  readonly playbackState = computed(() => this.playingHere()?.state ?? null);

  readonly playingLine = computed(() => {
    const key = this.playingHere()?.key;
    return key?.startsWith('line:') ? Number(key.slice('line:'.length)) : null;
  });

  readonly samplingSpeaker = computed(() => {
    const now = this.playingHere();
    if (!now?.key.startsWith('sample:') || now.state === 'paused') return null;
    return now.speaker;
  });

  readonly playingWho = computed<PlaybackSpeaker | null>(() => {
    const line = this.playingLine();
    if (line !== null) {
      const shown = this.lines()[line];
      return shown ? { label: shown.speaker, speaker: shown.diarized } : null;
    }
    const sampled = this.playingHere()?.speaker;
    const speaker = this.speakers().find((s) => s.id === sampled);
    return speaker ? { label: speaker.label, speaker } : null;
  });

  readonly canSample = computed(() => this.canName() && (this.playableSecs() ?? 0) > 0);

  readonly missingAudio = computed(
    () =>
      this.canName() &&
      this.lines().some((line) => this.playableSecs() !== null && !this.lineAvailable(line))
  );

  /**
   * The labels whose lines are highlighted: the one label being named, since a name changes only
   * its lines, else every label of the person hovered.
   */
  readonly highlightedIds = computed(() => {
    const named = this.naming()?.speaker;
    return named != null ? [named] : samePerson(this.speakers(), this.hoveredSpeaker());
  });

  /** The speaker the name dialog is open for. */
  readonly namingSpeaker = computed(() => {
    const id = this.naming()?.speaker;
    return this.speakers().find((s) => s.id === id) ?? null;
  });

  /** Names from before the last transcription that no speaker has now. */
  readonly nameSuggestions = computed(() => {
    const taken = this.speakers().flatMap((s) => (s.name ? [s.name] : []));
    return (this.session()?.previous_speaker_names ?? []).filter(
      (name) => !taken.some((t) => sameSpeakerName(t, name))
    );
  });

  /** Whether "Reapply names…" has names to offer and a speaker to give one to. */
  readonly canReapplyNames = computed(
    () => this.nameSuggestions().length > 0 && this.speakers().some((s) => !s.name)
  );

  /** What saving a typed name changes, for the speaker the dialog is open for. */
  readonly describeName = computed(() => {
    const target = this.namingSpeaker();
    const speakers = this.speakers();
    return (typed: string): string => (target ? nameChangeNote(target, speakers, typed) : '');
  });

  /** Lifecycle state of the active session ('' if none). */
  readonly status = computed<TranscriptStatus['state'] | ''>(
    () => this.session()?.status.state ?? ''
  );

  /** The open recording's list row (duration, size), once the list has it. */
  private readonly summary = computed(() => {
    const id = this.session()?.id;
    return this.transcription.recordings().find((r) => r.id === id) ?? null;
  });

  /** Shown name: the title, else the local start time. */
  readonly name = computed(() => {
    const s = this.session();
    return s ? recordingName(s) : '';
  });

  /** The name a cleared title falls back to (the input's placeholder). */
  readonly defaultName = computed(() => {
    const s = this.session();
    return s ? formatRecordingDate(s.created_at) : '';
  });

  /** The model the offline pass ran (or runs) with, from the list row or the snapshot. */
  private readonly finalizeModel = computed(
    () => this.summary()?.finalize_model ?? this.session()?.models_used.finalize ?? null
  );

  /** Start time (under a title), length, source and the language it is transcribed in. */
  readonly meta = computed(() => {
    const s = this.session();
    if (!s) return '';
    const parts = [
      s.title ? formatRecordingDate(s.created_at) : '',
      formatDuration(this.summary()?.duration_secs ?? 0),
      s.audio_source.label,
      LANGUAGE_NAME[s.language],
      speakerCountLine(this.speakers()),
    ];
    return parts.filter(Boolean).join(' · ');
  });

  /** Quality of the transcript on screen; null when there is none or it is not known. */
  private readonly shownQuality = computed(() => {
    const status = this.session()?.status;
    if (!status) return null;
    return shownTranscriptQuality(
      { status, finalize_model: this.finalizeModel(), segment_count: this.lines().length },
      this.transcription.highQualityModel()?.key
    );
  });

  /**
   * The state line: only what needs a look (recording, transcribing, put off, failed, a smaller
   * model). A good finished transcript gets none and never names its model.
   */
  readonly quality = computed<QualityLine | null>(() => {
    const amber = 'text-[var(--amber)]';
    switch (this.status()) {
      case 'recording':
        return { text: STATE_LABEL.recording, cls: 'text-[var(--red)]' };
      case 'paused':
        return { text: STATE_LABEL.paused, cls: amber };
      case 'finalizing':
        if (this.summary()?.queued) {
          return { text: 'Waiting for another transcription to finish', cls: amber };
        }
        return transcriptQuality(
          this.finalizeModel(),
          this.transcription.highQualityModel()?.key
        ) === 'smaller'
          ? { text: 'Transcribing with the smaller model', cls: amber }
          : { text: this.transcribingLabel(), cls: amber };
      case 'done':
      case 'postponed':
        if (this.smallerModel()) return { text: 'Made with a smaller model', cls: amber };
        if (this.status() === 'postponed') {
          return { text: STATE_LABEL.postponed, cls: 'text-[var(--ink-dim)]' };
        }
        return this.microphoneOnlyWithoutLabels()
          ? { text: MICROPHONE_ONLY_NO_LABELS, cls: 'text-[var(--ink-dim)]' }
          : null;
      case 'failed':
        return { text: STATE_LABEL.failed, cls: 'text-[var(--red)]' };
      default:
        return null;
    }
  });

  private readonly microphoneOnlyWithoutLabels = computed(
    () => this.speakerAttribution && this.session()?.audio_source.source.kind === 'microphone'
  );

  /**
   * How the transcript on screen came from a smaller model: a fallback offline pass, or only the
   * live text; null for a good one. The banner offers the fix.
   */
  readonly smallerModel = computed(() => {
    const quality = this.shownQuality();
    return quality === 'smaller' || quality === 'live' ? quality : null;
  });

  /** Whether the high-quality model is on disk, so Transcribe again would use it. */
  readonly bestModelReady = computed(
    () => this.transcription.highQualityModel()?.downloaded === true
  );

  /** A model download is running (this one or another). */
  readonly downloadBusy = computed(() => this.transcription.downloadingModelKey() !== null);

  /** Download button text, with progress while it runs. */
  readonly downloadLabel = computed(() => {
    const best = this.transcription.highQualityModel();
    if (best && this.transcription.downloadingModelKey() === best.key) {
      const p = this.transcription.downloadProgress();
      return p?.total_bytes
        ? `Downloading ${Math.round((p.downloaded_bytes / p.total_bytes) * 100)}%`
        : 'Downloading…';
    }
    return best
      ? `Download high-quality model (${formatBytes(best.size_bytes)})`
      : 'Download high-quality model';
  });

  /** Actions show once the capture is over: transcribing, finished, put off or failed. */
  readonly showActions = computed(() =>
    ['finalizing', 'done', 'postponed', 'failed'].includes(this.status())
  );

  /** A recording with no transcript to show (failed, or put off without live text): Transcribe leads. */
  readonly needsTranscription = computed(
    () => this.status() === 'failed' || (this.status() === 'postponed' && this.lines().length === 0)
  );

  /** What Later does: drop out of the queue, or stop the running transcription. */
  readonly laterTooltip = computed(() =>
    this.summary()?.queued ? LATER_QUEUED_TOOLTIP : LATER_RUNNING_TOOLTIP
  );

  /** Whether there is a transcript to copy, export or transcribe again: finished, or live text only. */
  readonly hasTranscript = computed(
    () => ['done', 'postponed'].includes(this.status()) && this.lines().length > 0
  );

  /** Continue recording: a finished recording, not an imported file, while nothing else records. */
  readonly canContinue = computed(
    () =>
      this.status() === 'done' &&
      this.session()?.audio_source.source.kind !== 'imported_file' &&
      !this.transcription.recording() &&
      this.transcription.pausedRecording() === null
  );

  /** "13 min · 12 MB" for the delete item and its confirmation. */
  readonly sizeLine = computed(() => {
    const row = this.summary();
    if (!row) return '';
    return [formatDuration(row.duration_secs), formatBytes(row.size_bytes)]
      .filter(Boolean)
      .join(' · ');
  });

  /** Which model Transcribe again would use. */
  readonly retranscribeHint = computed(() => {
    const model = this.bestModelReady()
      ? 'with the high-quality model'
      : 'with the model on this machine';
    const s = this.session();
    if (!s?.models_used.diarization) return model;
    return Object.keys(s.named_speakers ?? {}).length > 0
      ? `${model}. Speaker names will be detached and offered again.`
      : `${model}. Speaker numbers can change.`;
  });

  /** Why the last transcription failed, while the session is failed. */
  readonly failureReason = computed(() => {
    const st = this.session()?.status;
    return st?.state === 'failed' ? st.reason : '';
  });

  /** Uncommitted decode tail, shown as a muted line only while recording. */
  readonly draft = computed(() =>
    this.status() === 'recording' ? this.transcription.liveDraft() : ''
  );

  /** One line explaining an empty transcript body ('' when there is text, or nothing to say). */
  readonly emptyText = computed(() => {
    if (this.lines().length > 0 || this.draft()) return '';
    switch (this.status()) {
      case '':
        return 'Open a recording, or press Record to start one.';
      case 'recording':
        return this.session()?.models_used.live
          ? 'Listening…'
          : 'Recording. The transcript appears after you stop.';
      case 'paused':
        return 'Paused. Nothing is being recorded. Resume to add more, or stop to transcribe.';
      case 'finalizing':
        return 'The transcript appears here when transcription finishes. You can start another recording meanwhile.';
      case 'failed':
        return 'No transcript yet. Transcribe runs it again on the recorded audio.';
      case 'postponed':
        return 'Transcription was put off, so it does not slow this computer down. Press Transcribe when you are ready.';
      default:
        return 'No speech was recognized in this recording.';
    }
  });

  /** Screen-reader announcement of the open recording's state. */
  readonly announcement = computed(() => {
    switch (this.status()) {
      case 'recording':
        return 'Recording';
      case 'paused':
        return 'Recording paused';
      case 'finalizing':
        return 'Transcribing';
      case 'done':
        return 'Transcript ready';
      case 'postponed':
        return 'Transcription put off';
      case 'failed':
        return 'Transcription failed';
      default:
        return '';
    }
  });

  /**
   * Why sending is blocked ('' when it is not) — the service owns every reason but the
   * transcript-readiness gates, so the disabled state matches what the send would refuse.
   */
  readonly sendBlockedReason = computed(
    () => this.transcriptBlockedReason() || this.chat.newChatBlockedReason()
  );

  protected readonly attachLabel = computed(() =>
    this.prompts.asksWhich() ? 'Attach to new chat...' : 'Attach to new chat'
  );

  /**
   * Narrower than {@link sendBlockedReason} on purpose: an open conversation implies a
   * ready project, and `sendMessage` waits out a session start instead of refusing.
   */
  readonly appendBlockedReason = computed(() => {
    const own = this.transcriptBlockedReason();
    if (own) return own;
    if (this.chat.isStreamingFromState()) return NEW_CONVERSATION_STREAMING;
    return this.chat.hasConversation() ? '' : 'No open chat to attach to';
  });

  /** Finalize progress 0–100 (0 when not finalizing). */
  readonly finalizePct = computed(() => {
    const st = this.session()?.status;
    return st?.state === 'finalizing' ? Math.round(st.progress * 100) : 0;
  });

  private readonly progressTrack = signal<ProgressTrack | null>(null);

  readonly eta = computed(() => {
    const st = this.session()?.status;
    if (st?.state !== 'finalizing') return '';
    if (st.progress >= DIARIZE_START_PROGRESS && st.progress < DIARIZE_DONE_PROGRESS) {
      return 'telling speakers apart';
    }
    if (st.progress >= DECODE_DONE_PROGRESS) return 'almost done';
    const track = this.progressTrack();
    if (!track || track.sessionId !== this.sessionId()) return '';
    const anchor = track.samples[0];
    const latest = track.samples[track.samples.length - 1];
    if (
      latest.progress - anchor.progress < ETA_MIN_MOVED ||
      latest.at - anchor.at < ETA_MIN_ELAPSED_MS
    ) {
      return '';
    }
    const windowed = track.samples.find((s) => latest.at - s.at <= ETA_PACE_WINDOW_MS) ?? anchor;
    const from = latest.at - windowed.at >= ETA_MIN_PACE_SPAN_MS ? windowed : anchor;
    const moved = latest.progress - from.progress;
    if (moved <= 0) return '';
    const leftMs = ((latest.at - from.at) / moved) * (DECODE_DONE_PROGRESS - latest.progress);
    return leftMs < 60_000
      ? 'less than a minute left'
      : `about ${Math.ceil(leftMs / 60_000)} min left`;
  });

  /** The scrollable transcript body. */
  private readonly body = viewChild<ElementRef<HTMLDivElement>>('body');
  /** The title button that opens renaming (focus returns to it afterwards). */
  private readonly renameBtn = viewChild<ElementRef<HTMLButtonElement>>('renameBtn');
  /** The title field while renaming. */
  private readonly titleInput = viewChild<ElementRef<HTMLInputElement>>('titleInput');
  /** False once the user scrolls up; re-arms when they return to the bottom. */
  private readonly stickToBottom = signal(true);
  /** Id-only view of the session, so snapshot updates don't retrigger effects. */
  private readonly sessionId = computed(() => this.session()?.id ?? '');
  private copiedTimer: ReturnType<typeof setTimeout> | undefined;

  /** Wires the auto-scroll and progress-anchor effects (constructor = injection context). */
  constructor() {
    inject(DestroyRef).onDestroy(() => this.playback.stop());
    this.prompts.refresh().catch(() => undefined);
    effect(() => {
      const id = this.sessionId();
      const playable = this.canName();
      untracked(() => {
        const now = this.playback.current();
        if (now && (now.sessionId !== id || !playable)) this.playback.stop();
        this.playableSecs.set(null);
        if (id && playable) void this.refreshPlayable(id);
      });
    });
    effect(() => {
      this.sessionId();
      this.stickToBottom.set(true);
      this.renaming.set(false);
      this.confirmingDelete.set(false);
      this.openMenu.set(null);
      if (untracked(() => this.status()) === 'recording') {
        this.scrollToBottom();
      } else {
        this.scrollToTop();
      }
    });
    effect(() => {
      this.sessionId();
      this.status();
      this.segments();
      untracked(() => {
        this.naming.set(null);
        this.hoveredSpeaker.set(null);
      });
    });
    effect(() => {
      this.lines();
      this.draft();
      if (this.status() === 'recording' && this.stickToBottom()) this.scrollToBottom();
    });
    effect(() => {
      const st = this.session()?.status;
      const id = this.sessionId();
      const track = untracked(() => this.progressTrack());
      if (st?.state !== 'finalizing' || st.progress < DECODE_START_PROGRESS) {
        if (track) this.progressTrack.set(null);
        return;
      }
      const sample = { at: Date.now(), progress: st.progress };
      if (!track || track.sessionId !== id) {
        this.progressTrack.set({ sessionId: id, samples: [sample] });
      } else if (sample.progress !== track.samples[track.samples.length - 1].progress) {
        const kept = track.samples.filter(
          (s, i) => i === 0 || s.at >= sample.at - ETA_PACE_WINDOW_MS
        );
        this.progressTrack.set({ ...track, samples: [...kept, sample] });
      }
    });
  }

  /**
   * Button label carrying its blocked reason: a `disabled` button fires no hover or
   * focus events, so the tooltip alone never reaches keyboard or screen-reader users.
   * @param label - the visible button text.
   * @param reason - the blocked reason, '' when the button is live.
   */
  ariaLabel(label: string, reason: string): string {
    return reason ? `${label} (unavailable: ${reason})` : label;
  }

  /**
   * Opens one menu, or closes it when it is already open.
   * @param menu - the menu to toggle.
   */
  toggleMenu(menu: Exclude<OpenMenu, null>): void {
    this.openMenu.set(this.openMenu() === menu ? null : menu);
  }

  /** Closes any open menu. */
  closeMenus(): void {
    this.openMenu.set(null);
  }

  /**
   * Handles Escape.
   * @param event - the keydown.
   */
  onEscape(event: Event): void {
    const menuOpen = this.openMenu() !== null;
    if (this.openMenu() === 'chat') this.chatMenuBtn()?.nativeElement.focus();
    this.closeMenus();
    const target = event.target instanceof Element ? event.target : null;
    if (
      menuOpen ||
      this.naming() !== null ||
      target?.closest('input, textarea, [role="dialog"], [role="alertdialog"]')
    )
      return;
    this.playback.stop();
  }

  /**
   * Whether the line can be played.
   * @param line - the line.
   */
  lineAvailable(line: TranscriptLine): boolean {
    const playable = this.playableSecs();
    return playable !== null && line.startSecs < playable;
  }

  /**
   * Plays or pauses the line.
   * @param line - the line.
   * @param index - its index.
   */
  async togglePlay(line: TranscriptLine, index: number): Promise<void> {
    await this.toggle({
      sessionId: this.sessionId(),
      key: `line:${index}`,
      startSecs: line.startSecs,
      endSecs: line.endSecs,
      source: line.source ?? null,
      speaker: line.diarized?.id ?? null,
    });
  }

  /**
   * Plays or pauses a sample of the speaker.
   * @param speaker - the speaker id.
   */
  async toggleSample(speaker: number): Promise<void> {
    const sampleLine = this.lines()
      .filter((line) => line.diarized?.id === speaker && this.lineAvailable(line))
      .reduce<TranscriptLine | null>(
        (best, line) => (!best || sampleRank(line, best) > 0 ? line : best),
        null
      );
    if (!sampleLine) return;
    await this.toggle({
      sessionId: this.sessionId(),
      key: `sample:${speaker}`,
      startSecs: Math.max(sampleLine.startSecs, sampleLine.endSecs - SAMPLE_MAX_SECS),
      endSecs: sampleLine.endSecs,
      source: sampleLine.source ?? null,
      speaker,
    });
  }

  /**
   * Opens the name dialog from the bar.
   * @param request - the name request.
   */
  nameFromBar(request: NameRequest): void {
    this.openNaming(request, this.playingLine() ?? 'legend');
  }

  /**
   * Closes the open menu on a click outside the actions row.
   * @param event - any click in the document.
   */
  onDocumentClick(event: MouseEvent): void {
    if (this.openMenu() === null) return;
    const target = event.target as Element | null;
    if (!target?.closest?.('[data-menu-root]')) this.closeMenus();
  }

  /** Shows the delete confirmation. */
  askDelete(): void {
    this.closeMenus();
    this.confirmingDelete.set(true);
  }

  /** Deletes the open recording (audio and transcript) after its confirmation. */
  async remove(): Promise<void> {
    await this.runWorking(async (id) => {
      await this.transcription.delete(id);
      this.confirmingDelete.set(false);
    });
  }

  /** Records a new part onto the open finished recording. */
  async continueRecording(): Promise<void> {
    const s = this.session();
    this.closeMenus();
    if (!s || !this.canContinue()) return;
    try {
      await this.transcription.resumeRecording(s.id, this.transcription.liveTranscriptPreferred());
    } catch (e: unknown) {
      this.errorOccurred.emit(e instanceof Error ? e.message : String(e));
    }
  }

  /** Downloads the high-quality model, for a later Transcribe again. */
  async downloadBestModel(): Promise<void> {
    const best = this.transcription.highQualityModel();
    if (!best) return;
    try {
      await this.transcription.downloadModel(best.key);
    } catch (e: unknown) {
      this.errorOccurred.emit(e instanceof Error ? e.message : String(e));
    }
  }

  /** Tracks whether the user sits at (within 50 px of) the bottom. */
  onBodyScroll(): void {
    const el = this.body()?.nativeElement;
    if (!el) return;
    this.stickToBottom.set(el.scrollHeight - el.scrollTop - el.clientHeight < 50);
  }

  /** Opens the title field, focused. */
  startRename(): void {
    this.renaming.set(true);
    afterNextRender(
      {
        write: () => {
          const el = this.titleInput()?.nativeElement;
          el?.focus();
          el?.select();
        },
      },
      { injector: this.injector }
    );
  }

  /** Closes the title field without saving and puts focus back on the title. */
  cancelRename(): void {
    this.renaming.set(false);
    this.focusTitle();
  }

  /**
   * Stores the typed title (blank restores the default name) and closes the field.
   * @param value - the field's text.
   * @param refocus - put focus back on the title (Enter); a blur leaves it where the user clicked.
   */
  async saveTitle(value: string, refocus = false): Promise<void> {
    const s = this.session();
    if (!this.renaming() || !s) return;
    this.renaming.set(false);
    if (refocus) this.focusTitle();
    if (value.trim() === (s.title ?? '').trim()) return;
    try {
      await this.transcription.rename(s.id, value);
    } catch (e: unknown) {
      this.errorOccurred.emit(e instanceof Error ? e.message : String(e));
    }
  }

  /** Puts the running or queued transcription off; the audio waits for Transcribe. */
  async postpone(): Promise<void> {
    await this.runWorking((id) => this.transcription.postpone(id));
  }

  /** Runs the transcription over the recording's audio (failed, put off, or finished). */
  async transcribe(): Promise<void> {
    this.closeMenus();
    await this.runWorking((id) => this.transcription.transcribe(id));
  }

  /** Saves the transcript as Markdown where the user picks. */
  async exportMarkdown(): Promise<void> {
    await this.runWorking((id) => this.transcription.exportMarkdown(id));
  }

  /** Copies the Markdown transcript to the clipboard. */
  async copyMarkdown(): Promise<void> {
    const s = this.session();
    if (!s) return;
    try {
      const md = await this.transcription.getMarkdown(s.id);
      if (!this.clipboard.copy(md)) {
        this.errorOccurred.emit('could not copy the transcript to the clipboard');
        return;
      }
    } catch (e: unknown) {
      this.errorOccurred.emit(e instanceof Error ? e.message : String(e));
      return;
    }
    this.copied.set(true);
    clearTimeout(this.copiedTimer);
    this.copiedTimer = setTimeout(() => this.copied.set(false), COPIED_FEEDBACK_MS);
  }

  /** Shows the recording's audio file in Finder or Explorer. */
  async revealAudio(): Promise<void> {
    const s = this.session();
    if (!s) return;
    try {
      await this.transcription.revealAudio(s.id);
    } catch (e: unknown) {
      this.errorOccurred.emit(e instanceof Error ? e.message : String(e));
    }
  }

  /**
   * Stages the transcript for the chat composer, then opens the chat tab so the user can edit
   * the prompt before sending. Nothing leaves the machine here.
   * @param target - `'new-chat'` (default) or `'current-chat'` to keep the active thread.
   */
  async stageForChat(target: SendTarget = 'new-chat'): Promise<void> {
    const s = this.session();
    const blocked = target === 'new-chat' ? this.sendBlockedReason() : this.appendBlockedReason();
    this.closeMenus();
    if (!s || blocked) return;
    try {
      await this.prompts.refresh();
      const asks = this.prompts.asksWhich();
      const choice = asks ? await this.askWhichPrompt(target) : undefined;
      if (!asks || choice) await this.stage(s.id, target, choice);
    } catch (e: unknown) {
      this.errorOccurred.emit(e instanceof Error ? e.message : String(e));
    }
  }

  /** Opens the prompts card in Settings. */
  managePrompts(): void {
    this.closeMenus();
    void this.router.navigate(['/settings'], { fragment: TRANSCRIPT_PROMPTS_FRAGMENT });
  }

  /**
   * Opens the chat menu and moves focus into it from the keyboard.
   * @param event - the keydown on the chevron button.
   */
  onChatMenuButtonKeydown(event: KeyboardEvent): void {
    if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
      event.preventDefault();
      this.openMenu.set('chat');
      afterNextRender(
        () =>
          this.menuItems()
            .at(event.key === 'ArrowUp' ? -1 : 0)
            ?.focus(),
        {
          injector: this.injector,
        }
      );
    }
  }

  /**
   * Moves focus between the menu items with the arrow keys, Home and End.
   * @param event - the keydown inside the chat menu.
   */
  onChatMenuKeydown(event: KeyboardEvent): void {
    const items = this.menuItems();
    const at = items.indexOf(document.activeElement as HTMLElement);
    const targets: Record<string, number> = {
      ArrowDown: (at + 1) % items.length,
      ArrowUp: (at - 1 + items.length) % items.length,
      Home: 0,
      End: items.length - 1,
    };
    if (event.key in targets && items.length > 0) {
      event.preventDefault();
      items[targets[event.key]].focus();
    }
  }

  private async stage(
    sessionId: string,
    target: SendTarget,
    choice: TranscriptPrompt | undefined
  ): Promise<void> {
    this.sending.set(true);
    try {
      await this.transcription.stageForChat(sessionId, target, choice);
      await this.router.navigate(['/chat']);
    } catch (e: unknown) {
      this.errorOccurred.emit(e instanceof Error ? e.message : String(e));
    }
    this.sending.set(false);
  }

  private askWhichPrompt(target: SendTarget): Promise<TranscriptPrompt | undefined> {
    const trigger = target === 'new-chat' ? this.sendBtn() : this.chatMenuBtn();
    return openPromptPicker(
      this.dialog,
      { prompts: this.prompts.prompts(), target },
      trigger?.nativeElement
    );
  }

  private menuItems(): HTMLElement[] {
    const menu = this.host.nativeElement.querySelector('[data-testid="chat-menu"]');
    return Array.from(
      menu?.querySelectorAll<HTMLElement>('[role="menuitem"]:not(:disabled)') ?? []
    );
  }

  /**
   * Accessible name of a line's speaker label: "Name Speaker 2, 11 lines" or "Rename Marta, …".
   * @param id - the speaker number.
   */
  nameLabel(id: number): string {
    const speaker = this.speakers().find((s) => s.id === id);
    return speaker ? speakerActionLabel(speaker) : `Name ${numberLabel(id)}`;
  }

  /**
   * Opens the name dialog for a speaker, under its line or under the legend.
   * @param request - the speaker and the element focus returns to.
   * @param at - the index of the line it opens under, or 'legend'.
   */
  openNaming(request: NameRequest, at: number | 'legend'): void {
    if (!this.canName()) return;
    this.naming.set({ speaker: request.id, at, trigger: request.trigger });
  }

  /**
   * Opens the name dialog under the legend for the unnamed speaker with the most lines, where the
   * previous names are offered.
   * @param trigger - the button that asked, for focus afterwards.
   */
  reapplyNames(trigger: HTMLElement | null): void {
    const first = this.speakers().find((s) => !s.name);
    if (first) this.openNaming({ id: first.id, trigger }, 'legend');
  }

  /** Closes the name dialog and puts focus back where it was opened from. */
  closeNaming(): void {
    const trigger = this.naming()?.trigger;
    this.naming.set(null);
    if (trigger) {
      afterNextRender(
        { write: () => (trigger.isConnected ? trigger.focus() : undefined) },
        { injector: this.injector }
      );
    }
  }

  /**
   * Stores the typed name of the speaker the dialog is open for (blank takes the name away).
   * @param value - the field's text.
   */
  async saveSpeakerName(value: string): Promise<void> {
    const s = this.session();
    const target = this.naming();
    if (!s || !target) return;
    this.closeNaming();
    const current = this.namedSpeakers()[String(target.speaker)] ?? '';
    if (normalizeSpeakerName(value) === current) return;
    try {
      await this.transcription.renameSpeaker(s.id, target.speaker, value);
    } catch (e: unknown) {
      this.errorOccurred.emit(e instanceof Error ? e.message : String(e));
    }
  }

  /**
   * Runs one backend action on the open recording with `working` set, sending a failure to the
   * parent banner.
   * @param action - the call to make with the open recording's id.
   */
  private async runWorking(action: (id: string) => Promise<unknown>): Promise<void> {
    const s = this.session();
    if (!s) return;
    this.working.set(true);
    try {
      await action(s.id);
    } catch (e: unknown) {
      this.errorOccurred.emit(e instanceof Error ? e.message : String(e));
    } finally {
      this.working.set(false);
    }
  }

  /** "Transcribing 45 min of audio" when the model of the pass is not known. */
  private transcribingLabel(): string {
    const length = formatDuration(this.summary()?.duration_secs ?? 0);
    return length ? `Transcribing ${length} of audio` : 'Transcribing';
  }

  /** Moves focus back to the title button once it is rendered again. */
  private focusTitle(): void {
    afterNextRender(
      { write: () => this.renameBtn()?.nativeElement.focus() },
      { injector: this.injector }
    );
  }

  /** Why the transcript itself cannot go to a chat yet ('' when it can). */
  private transcriptBlockedReason(): string {
    switch (this.status()) {
      case 'recording':
      case 'paused':
        return 'Stop the recording first';
      case 'finalizing':
        return 'Available when the transcript is ready.';
      default:
        return this.lines().length === 0 ? 'This recording has no transcript yet' : '';
    }
  }

  /** Pins the transcript body to the bottom after Angular commits new lines. */
  private scrollToBottom(): void {
    afterNextRender(
      {
        write: () => {
          const el = this.body()?.nativeElement;
          if (el) el.scrollTop = el.scrollHeight;
        },
      },
      { injector: this.injector }
    );
  }

  /** Resets the transcript body to the top (opening a finished session). */
  private scrollToTop(): void {
    afterNextRender(
      {
        write: () => {
          const el = this.body()?.nativeElement;
          if (el) el.scrollTop = 0;
        },
      },
      { injector: this.injector }
    );
  }

  private async toggle(request: PlaybackRequest): Promise<void> {
    try {
      await this.playback.toggle(request);
    } catch (e) {
      this.errorOccurred.emit(e instanceof Error ? e.message : String(e));
      await this.refreshPlayable(request.sessionId);
    }
  }

  private async refreshPlayable(id: string): Promise<void> {
    try {
      const secs = await this.playback.playableSecs(id);
      if (this.sessionId() === id) this.playableSecs.set(secs);
    } catch (e) {
      if (this.sessionId() !== id) return;
      this.playableSecs.set(null);
      this.errorOccurred.emit(e instanceof Error ? e.message : String(e));
    }
  }
}

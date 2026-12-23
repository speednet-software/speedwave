/** PL/EN (forced; never auto-detected). */
export type Language = 'pl' | 'en';

/** What to capture, or `imported_file` for a recording imported from an audio file. */
export type AudioSource =
  | { kind: 'system_wide' }
  | { kind: 'microphone'; device: string | null }
  | { kind: 'mixed'; mic: string | null }
  | { kind: 'imported_file' };

/** The audio files an import takes, as `import.rs::supported_formats` names them. */
export const IMPORT_FORMATS_LABEL = 'WAV, MP3, M4A, MP4, FLAC or OGG';

/** Longest name a user can give a speaker, or themselves (Rust `SPEAKER_NAME_MAX_CHARS`). */
export const SPEAKER_NAME_MAX_CHARS = 40;

/** One chat prompt the user saved for a transcript (Rust `TranscriptPrompt`). */
export interface TranscriptPrompt {
  name: string;
  text: string;
}

export const RECORDING_UNAVAILABLE =
  "Recording file not found. It was moved or deleted, so lines can't be played.";

/** The kind of an {@link AudioSource}. */
export type AudioSourceKind = AudioSource['kind'];

/** A capturable source the user can pick. */
export interface AudioSourceInfo {
  source: AudioSource;
  label: string;
}

/** A word with its time span (populated only when word_timestamps is set). */
export interface Word {
  text: string;
  /** Serde-serialized `Duration` = `{ secs, nanos }`. */
  start: { secs: number; nanos: number };
  end: { secs: number; nanos: number };
}

/** Channel a segment was decoded from (absent on mono captures and old transcripts). */
export type TranscriptSource = 'system' | 'mic';

/** One transcript segment. */
export interface Segment {
  start: { secs: number; nanos: number };
  end: { secs: number; nanos: number };
  text: string;
  words: Word[];
  source?: TranscriptSource | null;
  speaker_id?: number | null;
}

/** Which models were used for each pass of a session. */
export interface ModelsUsed {
  /** Live-pass model key; null = record-only for the current part (drives the record-only UI). */
  live: string | null;
  finalize: string | null;
  diarization?: string | null;
}

/** Lifecycle of a recording. */
export type TranscriptStatus =
  | { state: 'recording' }
  | { state: 'paused' }
  | { state: 'finalizing'; progress: number }
  | { state: 'done' }
  | { state: 'postponed' }
  | { state: 'failed'; reason: string };

/**
 * The transcript on screen: the offline pass's segments once it ran, else the live ones (Rust
 * `effective_segments`).
 * @param session - the session.
 */
export function effectiveSegments(session: TranscriptSession): Segment[] {
  return session.final_segments ?? session.live_segments;
}

/**
 * Whether a session in this status can still change; `done`, `postponed` and `failed` wait for the
 * user, a paused one waits for Resume or Stop.
 * @param status - the session's lifecycle status.
 */
export function isSessionOngoing(status: TranscriptStatus): boolean {
  switch (status.state) {
    case 'recording':
    case 'paused':
    case 'finalizing':
      return true;
    case 'done':
    case 'postponed':
    case 'failed':
      return false;
  }
}

/** One transcript session — the persisted artifact. */
export interface TranscriptSession {
  id: string;
  /** RFC 3339 (`YYYY-MM-DDTHH:MM:SSZ`). */
  created_at: string;
  /** User-given name (absent until renamed; the UI then shows the local start time). */
  title?: string | null;
  language: Language;
  audio_source: AudioSourceInfo;
  status: TranscriptStatus;
  live_segments: Segment[];
  final_segments: Segment[] | null;
  audio_path: string | null;
  /** Extra audio parts recorded by resumes (absent on never-resumed sessions). */
  audio_parts?: string[];
  /** Capture warnings currently raised, in arrival order (absent when none are). */
  active_warnings?: CaptureWarning[];
  models_used: ModelsUsed;
  diarization_secs?: number | null;
  /** Names the user gave the speakers, by speaker number (absent until one is named). */
  named_speakers?: Record<string, string>;
  /** Names the speakers had before a pass numbered them again (absent when there are none). */
  previous_speaker_names?: string[];
  last_seq: number;
}

/** One row of the recordings list (`list_transcripts`); mirrors Rust `TranscriptSummary`. */
export interface TranscriptSummary {
  id: string;
  /** RFC 3339 UTC. */
  created_at: string;
  title: string | null;
  language: Language;
  source_label: string;
  status: TranscriptStatus;
  /** Recorded audio across every part (0 while a part is still being written). */
  duration_secs: number;
  segment_count: number;
  /** First non-empty line of the transcript, shortened. */
  preview: string | null;
  /** Audio plus transcript on disk. */
  size_bytes: number;
  /** Model of the offline pass that made (or is making) the transcript; null before one ran. */
  finalize_model: string | null;
  /** True while the offline pass waits for another recording's pass to finish. */
  queued: boolean;
}

/** Non-fatal capture-health warnings — mirrors Rust `CaptureWarning`. */
export type CaptureWarning =
  | 'system_audio_silent'
  | 'microphone_stalled'
  | 'system_audio_stalled'
  | 'audio_dropped'
  | 'recording_part_missing'
  | 'speaker_attribution_failed'
  | 'speaker_model_missing';

/** `request_microphone_permission` outcome — mirrors Rust `MicPermission`. */
export type MicPermission = 'granted' | 'denied' | 'previously_denied';

/** `microphone_permission_status` state — mirrors Rust `MicPermissionStatus`. */
export type MicPermissionStatus = 'granted' | 'denied' | 'undetermined';

/** Live event on a `transcript_event::<id>` channel. `seq` is monotonic per session. */
export type TranscriptEvent =
  | { kind: 'segment_appended'; seq: number; segment: Segment }
  | { kind: 'live_draft'; seq: number; text: string }
  | { kind: 'status_changed'; seq: number; status: TranscriptStatus }
  | { kind: 'finalize_progress'; seq: number; progress: number }
  | { kind: 'capture_warning'; seq: number; warning: CaptureWarning }
  | { kind: 'capture_warning_cleared'; seq: number; warning: CaptureWarning }
  | {
      kind: 'final_segments_ready';
      seq: number;
      segments: Segment[];
      previous_speaker_names: string[];
    }
  | { kind: 'audio_level'; seq: number; levels: number[] }
  | { kind: 'finished'; seq: number };

/** `start_transcription` command return type. */
export interface StartAck {
  session_id: string;
  event_name: string;
  snapshot: TranscriptSession;
}

/** `subscribe_transcript` command return type. */
export interface SubscribeAck {
  event_name: string;
  snapshot: TranscriptSession;
}

/** Status of one catalogue model on disk. */
export interface ModelStatusEntry {
  key: string;
  downloaded: boolean;
  size_bytes: number;
  path: string | null;
}

/** `list_transcription_models` command return type. */
export interface ModelsAck {
  whisper: ModelStatusEntry[];
  total_bytes_used: number;
}

/** One model the pipeline needs, with its on-disk state. */
export interface RecommendedModelEntry {
  key: string;
  display_name: string;
  size_bytes: number;
  downloaded: boolean;
  downloading: boolean;
}

/** The host's GPU class (ADR-085); mirrors Rust `GpuClass`. */
export type GpuClass = 'none' | 'integrated' | 'discrete';

/**
 * `recommended_transcription_model` — the live model plus the offline-pass model when this
 * host needs a different one, and the optional speaker-diarization model. Mirrors Rust
 * `RecommendedModelAck`.
 */
export interface RecommendedModelAck {
  live: RecommendedModelEntry;
  finalize: RecommendedModelEntry | null;
  diarization: RecommendedModelEntry;
  accel_label: string;
  gpu_class: GpuClass;
}

/** Per-update payload of the `transcription_model_status` Tauri event. */
export interface DownloadProgress {
  model_key: string;
  downloaded_bytes: number;
  total_bytes: number | null;
}

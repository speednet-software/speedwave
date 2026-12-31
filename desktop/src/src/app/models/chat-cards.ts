import type { StreamChunk } from './chat';
import type { ClaudeSessionInfoState } from './claude-control';

/** One saved chat card. */
export interface OpenCard {
  card_id: string;
  project: string;
  session_id: string | null;
  turn_in_progress: boolean;
}

interface OpenCards {
  cards: OpenCard[];
  active_card_id: string | null;
}

/** What the user bubble shows of an attachment. */
export type AttachmentBlock =
  | { type: 'image'; media_type: string; alt: string }
  | { type: 'file'; filename: string; size_bytes: number };

interface TurnBuffer {
  chunks: StreamChunk[];
  truncated: boolean;
  prompt: string | null;
  attachments: AttachmentBlock[];
}

/** The chat module's view of one tab. */
export interface TabSnapshot {
  tab_id: string;
  project: string;
  session_id: string | null;
  running: boolean;
  history_until: number | null;
  session_info: ClaudeSessionInfoState;
  turn: TurnBuffer;
  last_seq: number;
}

/** The result of `attach_chat`. */
export interface ChatSnapshot {
  cards: OpenCards;
  tabs: TabSnapshot[];
}

/** The number the backend gives an event of a card; old payloads carry none. */
export interface EventNumber {
  seq?: number;
}

export const CHAT_RESYNC_REQUIRED_EVENT = 'chat_resync_required';

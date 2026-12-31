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

interface TurnBuffer {
  chunks: StreamChunk[];
  truncated: boolean;
  prompt: string | null;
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
}

/** The result of `attach_chat`. */
export interface ChatSnapshot {
  cards: OpenCards;
  tabs: TabSnapshot[];
}

export const CHAT_RESYNC_REQUIRED_EVENT = 'chat_resync_required';

import type { StreamChunk } from './chat';
import type { ClaudeSessionInfoState } from './claude-control';

/** One saved chat card; mirrors `OpenCard` in `speedwave-runtime`. */
export interface OpenCard {
  card_id: string;
  project: string;
  session_id: string | null;
  turn_in_progress: boolean;
}

/** The saved chat cards in strip order; mirrors `OpenCards` in `speedwave-runtime`. */
export interface OpenCards {
  cards: OpenCard[];
  active_card_id: string | null;
}

/** The fragments of a tab's running turn; mirrors `TurnBuffer` in `speedwave-runtime`. */
export interface TurnBuffer {
  chunks: StreamChunk[];
  truncated: boolean;
}

/** What the module knows about one tab; mirrors `TabSnapshot` in `speedwave-runtime`. */
export interface TabSnapshot {
  tab_id: string;
  project: string;
  session_id: string | null;
  running: boolean;
  history_until: number | null;
  session_info: ClaudeSessionInfoState;
  turn: TurnBuffer;
}

/** What `attach_chat` returns; mirrors `ChatSnapshot` in `speedwave-runtime`. */
export interface ChatSnapshot {
  cards: OpenCards;
  tabs: TabSnapshot[];
}

/** Tauri event the backend emits when the webview lost chat events and must read `attach_chat` again. */
export const CHAT_RESYNC_REQUIRED_EVENT = 'chat_resync_required';

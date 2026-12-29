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

/** What a tab contributes to its saved card. */
export interface CardState {
  sessionId: string | null;
  turnInProgress: boolean;
}

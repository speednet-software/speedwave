import type { ChatSessionEventKind } from '../../models/notifications';
import type { ProjectStatus } from '../../services/project-state.service';
import { blocksToPlainText, type ChatSessionStore } from '../../services/chat-session-store';

const TITLE_MAX_CHARS = 24;

const STARTING_STATUSES: ReadonlySet<ProjectStatus> = new Set([
  'loading',
  'system_check',
  'checking',
  'starting',
  'rebuilding',
]);

const UNSEEN_LABELS: Readonly<Record<ChatSessionEventKind, string>> = {
  turn_finished: 'Finished',
  awaiting_input: 'Waiting for your answer',
  session_error: 'Error',
};

/** What a chat tab shows, in the tab strip and in the Ctrl+Tab switcher. */
export interface ChatTabRow {
  readonly id: string;
  readonly title: string;
  readonly fullTitle: string;
  readonly streaming: boolean;
  readonly ended: boolean;
  readonly unseen: ChatSessionEventKind | null;
  readonly active: boolean;
  readonly project: string;
  readonly readOnly: boolean;
  readonly starting: boolean;
  readonly failed: boolean;
  readonly tooltip: string | null;
  readonly ariaLabel: string;
}

/**
 * Builds what a tab shows from its store.
 * @param id - The tab's id.
 * @param store - The tab's session store.
 * @param active - Whether it is the active tab.
 * @param readOnly - Whether the tab's project is read-only.
 * @returns The tab's row.
 */
export function chatTabRow(
  id: string,
  store: ChatSessionStore,
  active: boolean,
  readOnly: boolean
): ChatTabRow {
  const fullTitle = tabTitle(store).trim();
  const title = truncateTitle(fullTitle);
  const unseen = store.unseenEvent();
  const streaming = store.isStreamingFromState() && unseen !== 'awaiting_input';
  const ended = store.sessionEnded();
  const { status } = store.projectStart();
  const failed = status === 'error' || status === 'check_failed';
  const starting = STARTING_STATUSES.has(status);
  return {
    id,
    title,
    fullTitle,
    streaming,
    ended,
    unseen,
    active,
    project: store.project,
    readOnly,
    starting,
    failed,
    tooltip: tabTooltip(fullTitle, title, unseen, starting, failed),
    ariaLabel: tabAriaLabel(title, streaming, ended, unseen, failed),
  };
}

function tabTitle(store: ChatSessionStore): string {
  let result = store.title();
  if (!result) {
    const firstUser = store.messagesFromState().find((m) => m.role === 'user');
    result = firstUser ? blocksToPlainText(firstUser.blocks) : '';
  }
  return result || 'New chat';
}

function truncateTitle(text: string): string {
  const points = Array.from(text);
  if (points.length <= TITLE_MAX_CHARS) return text;
  return `${points.slice(0, TITLE_MAX_CHARS).join('').trimEnd()}…`;
}

function tabTooltip(
  fullTitle: string,
  title: string,
  unseen: ChatSessionEventKind | null,
  starting: boolean,
  failed: boolean
): string | null {
  const truncated = fullTitle !== title ? fullTitle : null;
  let tooltip = truncated;
  if (unseen) {
    tooltip = truncated ? `${UNSEEN_LABELS[unseen]}: ${truncated}` : UNSEEN_LABELS[unseen];
  }
  const state = failed ? 'Project failed to start' : starting ? 'Project starting' : null;
  let result = tooltip;
  if (state) result = tooltip ? `${tooltip}. ${state}` : state;
  return result;
}

function tabAriaLabel(
  title: string,
  streaming: boolean,
  ended: boolean,
  unseen: ChatSessionEventKind | null,
  failed: boolean
): string {
  const states = [
    failed ? 'project failed to start' : '',
    unseen ? UNSEEN_LABELS[unseen].toLowerCase() : '',
    ended ? 'session ended' : streaming ? 'streaming' : '',
  ].filter((state) => state !== '');
  return `Switch to tab: ${[title, ...states].join(', ')}`;
}

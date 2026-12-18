import type { ChatMessage, MessageBlock } from '../../models/chat';

/** A block that belongs in a work-steps group. */
export type WorkStepBlock = Extract<MessageBlock, { type: 'thinking' | 'tool_use' }>;

/** Consecutive thinking and tool_use blocks of one message, shown as one status pill. */
export interface WorkStepsGroup {
  key: string;
  blocks: readonly WorkStepBlock[];
  stepCount: number;
  errorCount: number;
  running: boolean;
}

interface GroupSource {
  blocks: readonly MessageBlock[];
  streaming: boolean;
}

type Segment =
  { kind: 'block'; block: MessageBlock; index: number } | { kind: 'steps'; group: WorkStepsGroup };

export const LIVE_MESSAGE_ID = 'live';

/**
 * Splits a message's blocks into blocks that stay in the chat and groups of work steps.
 * @param id - Id of the message, the first part of every group key.
 * @param blocks - The message's blocks.
 * @param streaming - Whether the message is still streaming.
 */
export function segmentBlocks(
  id: string,
  blocks: readonly MessageBlock[],
  streaming: boolean
): Segment[] {
  const segments: Segment[] = [];
  let run: WorkStepBlock[] = [];
  let runStart = 0;

  const closeRun = (): void => {
    if (run.length === 0) return;
    segments.push({ kind: 'steps', group: buildGroup(id, runStart, run) });
    run = [];
  };

  blocks.forEach((block, index) => {
    if (isWorkStep(block)) {
      if (run.length === 0) runStart = index;
      run.push(block);
      return;
    }
    closeRun();
    segments.push({ kind: 'block', block, index });
  });
  closeRun();

  const last = segments[segments.length - 1];
  if (streaming && last?.kind === 'steps') last.group.running = true;
  return segments;
}

/**
 * Id that keys a finished chat entry's groups.
 * @param entry - The chat entry.
 */
export function messageId(entry: ChatMessage): string {
  return entry.uuid ?? String(entry.timestamp);
}

/**
 * Re-keys a live group onto the entry the finished turn became; other keys pass through.
 * @param key - Group key, possibly of the live message.
 * @param entries - Finished chat entries, the finished turn last.
 */
export function finishedKey(key: string, entries: readonly ChatMessage[]): string | null {
  if (!key.startsWith(`${LIVE_MESSAGE_ID}:`)) return key;
  const entry = entries.filter((e) => e.role === 'assistant').pop();
  return entry ? `${messageId(entry)}${key.slice(LIVE_MESSAGE_ID.length)}` : null;
}

/**
 * Finds the group a key names, in the finished entries or in the live message.
 * @param key - Group key from {@link segmentBlocks}.
 * @param entries - Finished chat entries.
 * @param liveBlocks - Blocks of the message being streamed.
 * @param streaming - Whether a message is being streamed.
 */
export function findGroup(
  key: string,
  entries: readonly ChatMessage[],
  liveBlocks: readonly MessageBlock[],
  streaming: boolean
): WorkStepsGroup | null {
  const id = key.slice(0, key.lastIndexOf(':'));
  const source =
    id === LIVE_MESSAGE_ID ? liveSource(liveBlocks, streaming) : entrySource(id, entries);
  if (!source) return null;
  const match = segmentBlocks(id, source.blocks, source.streaming).find(
    (s) => s.kind === 'steps' && s.group.key === key
  );
  return match?.kind === 'steps' ? match.group : null;
}

function liveSource(liveBlocks: readonly MessageBlock[], streaming: boolean): GroupSource | null {
  return streaming && liveBlocks.length > 0 ? { blocks: liveBlocks, streaming: true } : null;
}

function entrySource(id: string, entries: readonly ChatMessage[]): GroupSource | null {
  const entry = entries.find((e) => messageId(e) === id);
  return entry ? { blocks: entry.blocks, streaming: false } : null;
}

function isWorkStep(block: MessageBlock): block is WorkStepBlock {
  return block.type === 'thinking' || block.type === 'tool_use';
}

function buildGroup(
  id: string,
  firstIndex: number,
  blocks: readonly WorkStepBlock[]
): WorkStepsGroup {
  return {
    key: `${id}:${firstIndex}`,
    blocks,
    stepCount: blocks.length,
    errorCount: blocks.filter((b) => b.type === 'tool_use' && b.tool.status === 'error').length,
    running: false,
  };
}

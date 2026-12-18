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

type Segment =
  { kind: 'block'; block: MessageBlock; index: number } | { kind: 'steps'; group: WorkStepsGroup };

/**
 * Splits blocks into chat blocks and work-steps groups.
 * @param timestamp - Timestamp of the message.
 * @param blocks - The message's blocks.
 * @param streaming - Whether the message is still streaming.
 */
export function segmentBlocks(
  timestamp: number,
  blocks: readonly MessageBlock[],
  streaming: boolean
): Segment[] {
  const segments: Segment[] = [];
  let run: WorkStepBlock[] = [];
  let runStart = 0;

  const closeRun = (): void => {
    if (run.length === 0) return;
    segments.push({ kind: 'steps', group: buildGroup(timestamp, runStart, run) });
    run = [];
  };

  blocks.forEach((block, index) => {
    if (isWorkStep(block)) {
      if (run.length === 0) runStart = index;
      run.push(block);
      return;
    }
    if (!isRenderedInChat(block)) return;
    closeRun();
    segments.push({ kind: 'block', block, index });
  });
  closeRun();

  const groups = segments.flatMap((s) => (s.kind === 'steps' ? [s.group] : []));
  if (streaming && groups.length > 0) groups[groups.length - 1].running = true;
  return segments;
}

/**
 * Whether a step is a tool call that ended in error.
 * @param block - The step.
 */
export function isFailedStep(block: WorkStepBlock): boolean {
  return block.type === 'tool_use' && block.tool.status === 'error';
}

/**
 * Finds the group with a key.
 * @param key - Group key.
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
  const messages = entries.map((e) => ({
    timestamp: e.timestamp,
    blocks: e.blocks,
    streaming: false,
  }));
  if (streaming) messages.push({ timestamp: 0, blocks: liveBlocks, streaming });
  for (const m of messages) {
    for (const segment of segmentBlocks(m.timestamp, m.blocks, m.streaming)) {
      if (segment.kind === 'steps' && segment.group.key === key) return segment.group;
    }
  }
  return null;
}

function isWorkStep(block: MessageBlock): block is WorkStepBlock {
  return block.type === 'thinking' || block.type === 'tool_use';
}

function isRenderedInChat(block: MessageBlock): boolean {
  return (
    block.type === 'text' ||
    block.type === 'ask_user' ||
    block.type === 'permission_prompt' ||
    block.type === 'error' ||
    block.type === 'chip'
  );
}

function buildGroup(
  timestamp: number,
  firstIndex: number,
  blocks: readonly WorkStepBlock[]
): WorkStepsGroup {
  const firstTool = blocks.find((b) => b.type === 'tool_use');
  return {
    key: firstTool?.type === 'tool_use' ? firstTool.tool.tool_id : `${timestamp}:${firstIndex}`,
    blocks,
    stepCount: blocks.length,
    errorCount: blocks.filter(isFailedStep).length,
    running: false,
  };
}

import type { ChatMessage, MessageBlock } from '../../models/chat';

/** A block that belongs in a work-steps group. */
export type WorkStepBlock = Extract<MessageBlock, { type: 'thinking' | 'tool_use' }>;

/** All thinking and tool_use blocks of one message, shown as one status pill. */
export interface WorkStepsGroup {
  entryIndex: number | null;
  blocks: readonly WorkStepBlock[];
  stepCount: number;
  errorCount: number;
  running: boolean;
}

/** Identity of a group: the message it belongs to, `null` for the live turn. */
export type GroupTarget = Pick<WorkStepsGroup, 'entryIndex'>;

/** The text of a pill or drawer header, with the error count apart so it can be coloured. */
export interface WorkStepsLabel {
  text: string;
  errors: string;
}

interface ChatBlock {
  block: MessageBlock;
  index: number;
}

interface TurnParts {
  chatBlocks: ChatBlock[];
  group: WorkStepsGroup | null;
}

/**
 * Splits a message into chat blocks and one work-steps group.
 * @param entryIndex - Index of the message among the chat entries, `null` for the live turn.
 * @param blocks - The message's blocks.
 * @param streaming - Whether the message is still streaming.
 */
export function splitTurn(
  entryIndex: number | null,
  blocks: readonly MessageBlock[],
  streaming: boolean
): TurnParts {
  const chatBlocks: ChatBlock[] = [];
  const steps: WorkStepBlock[] = [];

  blocks.forEach((block, index) => {
    if (isWorkStep(block)) steps.push(block);
    else if (isRenderedInChat(block)) chatBlocks.push({ block, index });
  });

  return { chatBlocks, group: steps.length > 0 ? buildGroup(entryIndex, steps, streaming) : null };
}

/**
 * Whether a step is a tool call that ended in error.
 * @param block - The step.
 */
export function isFailedStep(block: WorkStepBlock): boolean {
  return block.type === 'tool_use' && block.tool.status === 'error';
}

/**
 * The label of a group: `working… · step N` during the turn, `N steps` after it, with the error count apart.
 * @param group - The group.
 */
export function workStepsLabel(group: WorkStepsGroup): WorkStepsLabel {
  const { stepCount, errorCount, running } = group;
  const steps = `${stepCount} ${stepCount === 1 ? 'step' : 'steps'}`;
  const errors = errorCount === 1 ? '1 error' : `${errorCount} errors`;
  return running
    ? { text: `working… · step ${stepCount}`, errors: '' }
    : { text: steps, errors: errorCount === 0 ? '' : errors };
}

/**
 * Finds the group a target names.
 * @param target - The group's identity.
 * @param entries - Finished chat entries.
 * @param liveBlocks - Blocks of the message being streamed.
 * @param streaming - Whether a message is being streamed.
 */
export function findGroup(
  target: GroupTarget,
  entries: readonly ChatMessage[],
  liveBlocks: readonly MessageBlock[],
  streaming: boolean
): WorkStepsGroup | null {
  const { entryIndex } = target;
  const blocks =
    entryIndex === null ? liveBlocksOf(liveBlocks, streaming) : entries[entryIndex]?.blocks;
  return blocks ? splitTurn(entryIndex, blocks, entryIndex === null).group : null;
}

/**
 * Follows a target to its group.
 * @param target - The current target.
 * @param entries - Finished chat entries.
 * @param liveBlocks - Blocks of the message being streamed.
 * @param streaming - Whether a message is being streamed.
 */
export function syncTarget(
  target: GroupTarget,
  entries: readonly ChatMessage[],
  liveBlocks: readonly MessageBlock[],
  streaming: boolean
): GroupTarget | null {
  const settled = settleLive(target, entries, liveBlocks, streaming);
  const found = settled !== null && findGroup(settled, entries, liveBlocks, streaming) !== null;
  return found ? settled : null;
}

function liveBlocksOf(
  liveBlocks: readonly MessageBlock[],
  streaming: boolean
): readonly MessageBlock[] | undefined {
  return streaming ? liveBlocks : undefined;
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
  entryIndex: number | null,
  blocks: readonly WorkStepBlock[],
  streaming: boolean
): WorkStepsGroup {
  return {
    entryIndex,
    blocks,
    stepCount: blocks.length,
    errorCount: blocks.filter(isFailedStep).length,
    running: streaming,
  };
}

function settleLive(
  target: GroupTarget,
  entries: readonly ChatMessage[],
  liveBlocks: readonly MessageBlock[],
  streaming: boolean
): GroupTarget | null {
  if (streaming || target.entryIndex !== null) return target;
  if (liveBlocks.length > 0) return null;
  const lastAssistant = entries.map((e) => e.role).lastIndexOf('assistant');
  return lastAssistant >= 0 ? { entryIndex: lastAssistant } : null;
}

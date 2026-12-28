import type { ChatMessage, MessageBlock } from '../../models/chat';

/** A block that belongs in a work-steps group. */
export type WorkStepBlock = Extract<MessageBlock, { type: 'thinking' | 'tool_use' }>;

/** The work steps of one message. */
export interface WorkStepsGroup {
  entryIndex: number | null;
  blocks: readonly WorkStepBlock[];
  stepCount: number;
  errorCount: number;
  running: boolean;
}

/** Identity of a group. */
export type GroupTarget = Pick<WorkStepsGroup, 'entryIndex'>;

/** The label of a group. */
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
  const isLive = entryIndex === null;
  const messageStreaming = isLive && streaming;
  const blocks = isLive ? liveBlocks : entries[entryIndex]?.blocks;
  return blocks && (!isLive || streaming)
    ? splitTurn(entryIndex, blocks, messageStreaming).group
    : null;
}

/**
 * Splits a message into chat blocks and a group.
 * @param entryIndex - Index of the message, `null` for the live turn.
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
 * Builds the label of a group.
 * @param group - The group.
 */
export function workStepsLabel(group: WorkStepsGroup): WorkStepsLabel {
  return group.running ? runningLabel(group) : finishedLabel(group);
}

function runningLabel({ stepCount }: WorkStepsGroup): WorkStepsLabel {
  return { text: `working… · step ${stepCount}`, errors: '' };
}

function finishedLabel({ stepCount, errorCount }: WorkStepsGroup): WorkStepsLabel {
  const steps = `${stepCount} ${stepCount === 1 ? 'step' : 'steps'}`;
  const errors = errorCount === 0 ? '' : `${errorCount} ${errorCount === 1 ? 'error' : 'errors'}`;
  return { text: steps, errors };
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

/**
 * Whether a step is a tool call that ended in error.
 * @param block - The step.
 */
export function isFailedStep(block: WorkStepBlock): boolean {
  return block.type === 'tool_use' && block.tool.status === 'error';
}

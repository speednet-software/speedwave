import { describe, it, expect } from 'vitest';
import type { ChatMessage, MessageBlock, ToolUseBlock } from '../../models/chat';
import {
  findGroup,
  isFailedStep,
  splitTurn,
  syncTarget,
  workStepsLabel,
  type GroupTarget,
  type WorkStepsGroup,
} from './work-steps';

const text = (content = 't'): MessageBlock => ({ type: 'text', content });
const thinking = (): MessageBlock => ({ type: 'thinking', content: 'hm', collapsed: true });
const tool = (id: string, status: ToolUseBlock['status'] = 'done'): MessageBlock => ({
  type: 'tool_use',
  tool:
    status === 'running'
      ? {
          type: 'tool_use',
          tool_id: id,
          tool_name: 'Read',
          tool_kind: 'read',
          input: { kind: 'read', file_path: '' },
          status,
        }
      : status === 'done'
        ? {
            type: 'tool_use',
            tool_id: id,
            tool_name: 'Read',
            tool_kind: 'read',
            input: { kind: 'read', file_path: '' },
            status,
            result: 'ok',
            result_is_error: false,
          }
        : {
            type: 'tool_use',
            tool_id: id,
            tool_name: 'Bash',
            tool_kind: 'bash',
            input: { kind: 'bash', command: '' },
            status,
            result: 'boom',
            result_is_error: true,
          },
});

const groupOf = (blocks: MessageBlock[], streaming = false): WorkStepsGroup | null =>
  splitTurn(0, blocks, streaming).group;

describe('splitTurn', () => {
  it('returns no group and no chat blocks for an empty list', () => {
    expect(splitTurn(0, [], false)).toEqual({ chatBlocks: [], group: null });
  });

  it('keeps a text-only message as chat blocks without a group', () => {
    const { chatBlocks, group } = splitTurn(0, [text('a'), text('b')], false);
    expect(chatBlocks.map((c) => c.index)).toEqual([0, 1]);
    expect(group).toBeNull();
  });

  it('keeps the block index of a chat block that follows steps', () => {
    const { chatBlocks } = splitTurn(0, [thinking(), text('a')], false);
    expect(chatBlocks).toEqual([{ block: text('a'), index: 1 }]);
  });

  it('folds steps interleaved with text into one group and keeps the text in order', () => {
    const { chatBlocks, group } = splitTurn(
      0,
      [thinking(), text('a'), tool('x'), text('b'), tool('y', 'error')],
      false
    );
    expect(group?.stepCount).toBe(3);
    expect(group?.blocks).toHaveLength(3);
    expect(chatBlocks.map((c) => c.index)).toEqual([1, 3]);
  });

  const visible: [string, MessageBlock][] = [
    ['text', text()],
    [
      'ask_user',
      {
        type: 'ask_user',
        question: { tool_id: 'q', questions: [], current_index: 0, answers: [] },
      },
    ],
    ['permission_prompt', { type: 'permission_prompt', command: 'ls' }],
    ['error', { type: 'error', content: 'x' }],
    ['chip', { type: 'chip', command: '/model', argument: 'opus' }],
  ];

  it.each(visible)('a %s block stays in the chat and does not split the group', (_n, block) => {
    const { chatBlocks, group } = splitTurn(0, [tool('a'), block, tool('b')], false);
    expect(chatBlocks).toEqual([{ block, index: 1 }]);
    expect(group?.stepCount).toBe(2);
  });

  const unrendered: [string, MessageBlock][] = [
    ['image', { type: 'image', media_type: 'image/png' }],
    ['file', { type: 'file', filename: 'a.txt', size_bytes: 1 }],
    ['turn_origin', { type: 'turn_origin', origin: 'scheduled' }],
  ];

  it.each(unrendered)('a %s block is neither a chat block nor a step', (_n, block) => {
    const { chatBlocks, group } = splitTurn(0, [tool('a'), block, tool('b')], false);
    expect(chatBlocks).toEqual([]);
    expect(group?.stepCount).toBe(2);
  });

  it('counts only tool_use blocks with status error as errors', () => {
    const group = groupOf([thinking(), tool('a'), tool('b', 'error'), tool('c', 'error')]);
    expect(group?.errorCount).toBe(2);
    expect(group?.stepCount).toBe(4);
  });

  it('counts Agent and Workflow tool calls as steps', () => {
    const agent = (id: string, name: string): MessageBlock => ({
      type: 'tool_use',
      tool: {
        type: 'tool_use',
        tool_id: id,
        tool_name: name,
        tool_kind: 'generic',
        input: { kind: 'generic', raw_json: '{}' },
        status: 'running',
      },
    });
    expect(groupOf([agent('a', 'Agent'), agent('w', 'Workflow')], true)?.stepCount).toBe(2);
  });

  it('runs the group only while the message streams', () => {
    expect(groupOf([tool('a'), text(), tool('b', 'running')], true)?.running).toBe(true);
    expect(groupOf([tool('a'), text(), tool('b')], false)?.running).toBe(false);
  });

  it('keeps the group running when a chat block follows its last step', () => {
    expect(groupOf([tool('a'), text()], true)?.running).toBe(true);
  });

  it('has no group for a streaming message without steps', () => {
    expect(groupOf([text()], true)).toBeNull();
  });

  it('names the message by its entry index, null for the live turn', () => {
    expect(splitTurn(3, [tool('a')], false).group?.entryIndex).toBe(3);
    expect(splitTurn(null, [tool('a')], true).group?.entryIndex).toBeNull();
  });

  it('keeps the group identity while steps are appended', () => {
    const before = splitTurn(null, [text(), thinking()], true).group;
    const after = splitTurn(null, [text(), thinking(), tool('a')], true).group;
    expect(after?.entryIndex).toBe(before?.entryIndex);
    expect(after?.stepCount).toBe(2);
  });
});

describe('isFailedStep', () => {
  const step = (block: MessageBlock): WorkStepsGroup['blocks'][number] =>
    block as WorkStepsGroup['blocks'][number];

  it('is true for a tool call that ended in error', () => {
    expect(isFailedStep(step(tool('a', 'error')))).toBe(true);
  });

  it('is false for finished and running tool calls and for thinking', () => {
    expect(isFailedStep(step(tool('a')))).toBe(false);
    expect(isFailedStep(step(tool('a', 'running')))).toBe(false);
    expect(isFailedStep(step(thinking()))).toBe(false);
  });
});

const entry = (timestamp: number, blocks: MessageBlock[]): ChatMessage => ({
  role: 'assistant',
  blocks,
  timestamp,
});

const target = (entryIndex: number | null): GroupTarget => ({ entryIndex });

describe('findGroup', () => {
  it('finds the group of a finished entry by its index', () => {
    const entries = [entry(10, [tool('a')]), entry(20, [text(), tool('b'), text(), tool('c')])];
    expect(findGroup(target(1), entries, [], false)?.stepCount).toBe(2);
  });

  it('gives two entries with the same timestamp their own groups', () => {
    const entries = [entry(10, [tool('a')]), entry(10, [tool('b'), tool('c')])];
    expect(findGroup(target(0), entries, [], false)?.stepCount).toBe(1);
    expect(findGroup(target(1), entries, [], false)?.stepCount).toBe(2);
  });

  it('returns null for a target that names no group', () => {
    expect(findGroup(target(5), [entry(10, [tool('a')])], [], false)).toBeNull();
    expect(findGroup(target(0), [entry(10, [text()])], [], false)).toBeNull();
    expect(findGroup(target(null), [], [tool('a')], false)).toBeNull();
  });

  it('finds the live group, running, while the message streams', () => {
    expect(findGroup(target(null), [], [thinking()], true)?.running).toBe(true);
  });
});

describe('syncTarget', () => {
  it('keeps the same target object while nothing changes', () => {
    const current = target(null);
    expect(syncTarget(current, [], [thinking()], true)).toBe(current);
  });

  it('moves the live group onto the entry the turn became', () => {
    const finished = [entry(5, [thinking()]), entry(10, [thinking(), text(), tool('a')])];
    const after = syncTarget(target(null), finished, [], false);
    expect(after).toEqual(target(1));
    expect(findGroup(after as GroupTarget, finished, [], false)?.stepCount).toBe(2);
  });

  it('returns null for a live group whose blocks are still live after streaming ended', () => {
    const previous = [entry(10, [thinking(), text()])];
    expect(syncTarget(target(null), previous, [thinking()], false)).toBeNull();
  });

  it('returns null when the group is gone', () => {
    expect(syncTarget(target(0), [entry(10, [text()])], [], false)).toBeNull();
    expect(syncTarget(target(null), [], [], false)).toBeNull();
  });
});

describe('workStepsLabel', () => {
  it('counts the steps so far while the turn runs, with no error part', () => {
    const group = groupOf([tool('a'), tool('b', 'error')], true) as WorkStepsGroup;
    expect(workStepsLabel(group)).toEqual({ text: 'working… · step 2', errors: '' });
  });

  it('counts steps and errors after the turn', () => {
    const group = groupOf([thinking(), tool('a'), tool('b', 'error'), tool('c', 'error')]);
    expect(workStepsLabel(group as WorkStepsGroup)).toEqual({
      text: '4 steps',
      errors: '2 errors',
    });
  });

  it('uses the singular for one step and one error', () => {
    const group = groupOf([tool('a', 'error')]);
    expect(workStepsLabel(group as WorkStepsGroup)).toEqual({ text: '1 step', errors: '1 error' });
  });

  it('has no error part for a clean turn', () => {
    expect(workStepsLabel(groupOf([tool('a')]) as WorkStepsGroup).errors).toBe('');
  });
});

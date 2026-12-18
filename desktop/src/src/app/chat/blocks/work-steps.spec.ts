import { describe, it, expect } from 'vitest';
import type { ChatMessage, MessageBlock, ToolUseBlock } from '../../models/chat';
import {
  findGroup,
  isFailedStep,
  segmentBlocks,
  syncTarget,
  type GroupTarget,
  type WorkStepsGroup,
} from './work-steps';

type Segment = ReturnType<typeof segmentBlocks>[number];

const text = (content = 't'): MessageBlock => ({ type: 'text', content });
const thinking = (): MessageBlock => ({ type: 'thinking', content: 'hm', collapsed: true });
const tool = (id: string, status: ToolUseBlock['status'] = 'done'): MessageBlock => ({
  type: 'tool_use',
  tool:
    status === 'running'
      ? { type: 'tool_use', tool_id: id, tool_name: 'Read', input_json: '{}', status }
      : status === 'done'
        ? {
            type: 'tool_use',
            tool_id: id,
            tool_name: 'Read',
            input_json: '{}',
            status,
            result: 'ok',
            result_is_error: false,
          }
        : {
            type: 'tool_use',
            tool_id: id,
            tool_name: 'Bash',
            input_json: '{}',
            status,
            result: 'boom',
            result_is_error: true,
          },
});

const groups = (segments: Segment[]): WorkStepsGroup[] =>
  segments.flatMap((s) => (s.kind === 'steps' ? [s.group] : []));

describe('segmentBlocks', () => {
  it('returns no segments for an empty list', () => {
    expect(segmentBlocks(1, [], false)).toEqual([]);
  });

  it('keeps a text-only message as plain blocks', () => {
    const segments = segmentBlocks(1, [text('a'), text('b')], false);
    expect(segments.map((s) => s.kind)).toEqual(['block', 'block']);
    expect(groups(segments)).toEqual([]);
  });

  it('keeps the block index of a block that stays in the chat', () => {
    const segments = segmentBlocks(1, [thinking(), text('a')], false);
    expect(segments[1]).toMatchObject({ kind: 'block', index: 1 });
  });

  it('folds consecutive thinking and tool_use blocks into one group', () => {
    const segments = segmentBlocks(1, [thinking(), tool('a'), tool('b', 'error'), text()], false);
    expect(segments.map((s) => s.kind)).toEqual(['steps', 'block']);
    const [group] = groups(segments);
    expect(group.stepCount).toBe(3);
    expect(group.blocks).toHaveLength(3);
  });

  it('splits two runs of steps separated by text into two groups', () => {
    const segments = segmentBlocks(1, [tool('a'), text(), tool('b'), tool('c')], false);
    expect(segments.map((s) => s.kind)).toEqual(['steps', 'block', 'steps']);
    expect(groups(segments).map((g) => g.stepCount)).toEqual([1, 2]);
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

  it.each(visible)('a %s block stays in the chat and splits the group', (_name, breaker) => {
    const segments = segmentBlocks(1, [tool('a'), breaker, tool('b')], false);
    expect(segments.map((s) => s.kind)).toEqual(['steps', 'block', 'steps']);
  });

  const unrendered: [string, MessageBlock][] = [
    ['image', { type: 'image', media_type: 'image/png' }],
    ['file', { type: 'file', filename: 'a.txt', size_bytes: 1 }],
    ['turn_origin', { type: 'turn_origin', origin: 'scheduled' }],
  ];

  it.each(unrendered)('a %s block neither splits a group nor becomes a segment', (_n, block) => {
    const segments = segmentBlocks(1, [tool('a'), block, tool('b')], false);
    expect(segments.map((s) => s.kind)).toEqual(['steps']);
    expect(groups(segments)[0].stepCount).toBe(2);
  });

  it('counts only tool_use blocks with status error as errors', () => {
    const [group] = groups(
      segmentBlocks(1, [thinking(), tool('a'), tool('b', 'error'), tool('c', 'error')], false)
    );
    expect(group.errorCount).toBe(2);
    expect(group.stepCount).toBe(4);
  });

  it('marks only the last group of a streaming message as running', () => {
    const segments = segmentBlocks(1, [tool('a'), text(), tool('b', 'running')], true);
    expect(groups(segments).map((g) => g.running)).toEqual([false, true]);
  });

  it.each(visible)('keeps the last group running when a %s block follows it', (_name, after) => {
    const segments = segmentBlocks(1, [tool('a'), after], true);
    expect(groups(segments).map((g) => g.running)).toEqual([true]);
  });

  it('marks no group as running when the message is not streaming', () => {
    const segments = segmentBlocks(1, [tool('a'), text(), tool('b')], false);
    expect(groups(segments).map((g) => g.running)).toEqual([false, false]);
  });

  it('identifies a group by its message timestamp, first index and first tool_id', () => {
    const [first, second, third] = groups(
      segmentBlocks(
        7,
        [thinking(), tool('a'), tool('b'), text(), tool('c'), text(), thinking()],
        false
      )
    );
    expect([first.timestamp, first.firstIndex, first.toolId]).toEqual([7, 0, 'a']);
    expect([second.timestamp, second.firstIndex, second.toolId]).toEqual([7, 4, 'c']);
    expect([third.timestamp, third.firstIndex, third.toolId]).toEqual([7, 6, null]);
  });

  it('keeps firstIndex and timestamp when blocks are appended to a group', () => {
    const before = groups(segmentBlocks(1, [text(), thinking()], true))[0];
    const after = groups(segmentBlocks(1, [text(), thinking(), tool('a')], true))[0];
    expect(after.firstIndex).toBe(before.firstIndex);
    expect(after.stepCount).toBe(2);
    expect(after.toolId).toBe('a');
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

const target = (timestamp: number, firstIndex: number, toolId: string | null): GroupTarget => ({
  timestamp,
  firstIndex,
  toolId,
});

describe('findGroup', () => {
  it('finds a group of a finished entry by tool_id', () => {
    const entries = [entry(10, [tool('a')]), entry(20, [text(), tool('b'), tool('c')])];
    expect(findGroup(target(0, 0, 'b'), entries, [], false)?.stepCount).toBe(2);
  });

  it('finds a group without a tool call by timestamp and first index', () => {
    const entries = [entry(10, [thinking()]), entry(20, [text(), thinking(), thinking()])];
    expect(findGroup(target(20, 1, null), entries, [], false)?.stepCount).toBe(2);
  });

  it('returns null for a target that names no group', () => {
    expect(findGroup(target(0, 0, 'zzz'), [entry(10, [tool('a')])], [], false)).toBeNull();
    expect(findGroup(target(99, 0, null), [entry(10, [thinking()])], [], false)).toBeNull();
  });

  it('finds the live group, running, while the message streams', () => {
    expect(findGroup(target(0, 0, null), [], [thinking()], true)?.running).toBe(true);
    expect(findGroup(target(0, 0, 'a'), [], [tool('a', 'running')], true)?.running).toBe(true);
  });
});

describe('syncTarget', () => {
  it('adopts the tool_id once the group has a tool call', () => {
    const live = [thinking(), tool('a', 'running')];
    expect(syncTarget(target(0, 0, null), [], live, true)).toEqual(target(0, 0, 'a'));
  });

  it('keeps the same target object while nothing changes', () => {
    const current = target(0, 0, null);
    expect(syncTarget(current, [], [thinking()], true)).toBe(current);
  });

  it('keeps a thinking-led group after the first tool call arrives and after the turn finishes', () => {
    const adopted = syncTarget(target(0, 0, null), [], [thinking(), tool('a')], true);
    const finished = [entry(10, [thinking(), tool('a'), text()])];
    const after = syncTarget(adopted as GroupTarget, finished, [], false);
    expect(findGroup(after as GroupTarget, finished, [], false)?.stepCount).toBe(2);
  });

  it('moves a thinking-only live group onto the entry the turn became', () => {
    const finished = [entry(5, [thinking()]), entry(10, [thinking(), text()])];
    const after = syncTarget(target(0, 0, null), finished, [], false);
    expect(after).toEqual(target(10, 0, null));
    expect(findGroup(after as GroupTarget, finished, [], false)?.stepCount).toBe(1);
  });

  it('returns null for a live group whose blocks are still live after streaming ended', () => {
    const previous = [entry(10, [thinking(), text()])];
    expect(syncTarget(target(0, 0, null), previous, [thinking()], false)).toBeNull();
  });

  it('returns null when the group is gone', () => {
    expect(syncTarget(target(0, 0, 'a'), [entry(10, [tool('b')])], [], false)).toBeNull();
    expect(syncTarget(target(0, 0, null), [], [], false)).toBeNull();
  });
});

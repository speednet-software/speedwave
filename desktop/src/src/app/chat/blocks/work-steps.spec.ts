import { describe, it, expect } from 'vitest';
import type { ChatMessage, MessageBlock, ToolUseBlock } from '../../models/chat';
import { finishedKey, findGroup, segmentBlocks, type WorkStepsGroup } from './work-steps';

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
    expect(segmentBlocks('m1', [], false)).toEqual([]);
  });

  it('keeps a text-only message as plain blocks', () => {
    const segments = segmentBlocks('m1', [text('a'), text('b')], false);
    expect(segments.map((s) => s.kind)).toEqual(['block', 'block']);
    expect(groups(segments)).toEqual([]);
  });

  it('keeps the block index of a block that stays in the chat', () => {
    const segments = segmentBlocks('m1', [thinking(), text('a')], false);
    expect(segments[1]).toMatchObject({ kind: 'block', index: 1 });
  });

  it('folds consecutive thinking and tool_use blocks into one group', () => {
    const segments = segmentBlocks(
      'm1',
      [thinking(), tool('a'), tool('b', 'error'), text()],
      false
    );
    expect(segments.map((s) => s.kind)).toEqual(['steps', 'block']);
    const [group] = groups(segments);
    expect(group.stepCount).toBe(3);
    expect(group.blocks).toHaveLength(3);
  });

  it('splits two runs of steps separated by text into two groups', () => {
    const segments = segmentBlocks('m1', [tool('a'), text(), tool('b'), tool('c')], false);
    expect(segments.map((s) => s.kind)).toEqual(['steps', 'block', 'steps']);
    expect(groups(segments).map((g) => g.stepCount)).toEqual([1, 2]);
  });

  const breakers: [string, MessageBlock][] = [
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
    ['image', { type: 'image', media_type: 'image/png' }],
    ['file', { type: 'file', filename: 'a.txt', size_bytes: 1 }],
    ['turn_origin', { type: 'turn_origin', origin: 'scheduled' }],
  ];

  it.each(breakers)('a %s block stays in the chat and splits the group', (_name, breaker) => {
    const segments = segmentBlocks('m1', [tool('a'), breaker, tool('b')], false);
    expect(segments.map((s) => s.kind)).toEqual(['steps', 'block', 'steps']);
  });

  it('counts only tool_use blocks with status error as errors', () => {
    const [group] = groups(
      segmentBlocks('m1', [thinking(), tool('a'), tool('b', 'error'), tool('c', 'error')], false)
    );
    expect(group.errorCount).toBe(2);
    expect(group.stepCount).toBe(4);
  });

  it('marks only the last group of a streaming message as running', () => {
    const segments = segmentBlocks('m1', [tool('a'), text(), tool('b', 'running')], true);
    expect(groups(segments).map((g) => g.running)).toEqual([false, true]);
  });

  it('marks no group as running when the message is not streaming', () => {
    const segments = segmentBlocks('m1', [tool('a'), text(), tool('b')], false);
    expect(groups(segments).map((g) => g.running)).toEqual([false, false]);
  });

  it('does not mark a group as running once text follows it', () => {
    const segments = segmentBlocks('m1', [tool('a'), text()], true);
    expect(groups(segments).map((g) => g.running)).toEqual([false]);
  });

  it('builds the key from the message id and the index of the first block', () => {
    const [first, second] = groups(segmentBlocks('m7', [tool('a'), text(), tool('b')], false));
    expect(first.key).toBe('m7:0');
    expect(second.key).toBe('m7:2');
  });

  it('keeps the key of a group when blocks are appended to it', () => {
    const before = groups(segmentBlocks('m1', [text(), tool('a')], true))[0];
    const after = groups(segmentBlocks('m1', [text(), tool('a'), thinking(), tool('b')], true))[0];
    expect(after.key).toBe(before.key);
    expect(after.stepCount).toBe(3);
  });
});

describe('findGroup', () => {
  const entry = (timestamp: number, blocks: MessageBlock[]): ChatMessage => ({
    role: 'assistant',
    blocks,
    timestamp,
  });

  it('finds a group of a finished entry by its key', () => {
    const entries = [entry(10, [tool('a')]), entry(20, [text(), tool('b'), tool('c')])];
    expect(findGroup('20:1', entries, [], false)?.stepCount).toBe(2);
  });

  it('returns null for a key that names no group', () => {
    expect(findGroup('99:0', [entry(10, [tool('a')])], [], false)).toBeNull();
  });

  it('finds a live group, running, while the message streams', () => {
    const group = findGroup('live:0', [], [tool('a', 'running')], true);
    expect(group?.running).toBe(true);
  });

  it('finds no live group once streaming has ended', () => {
    expect(findGroup('live:0', [entry(10, [tool('a')])], [], false)).toBeNull();
  });
});

describe('finishedKey', () => {
  const entry = (timestamp: number, role: ChatMessage['role']): ChatMessage => ({
    role,
    blocks: [],
    timestamp,
  });

  it('moves a live key onto the last assistant entry', () => {
    const entries = [entry(10, 'assistant'), entry(20, 'user'), entry(30, 'assistant')];
    expect(finishedKey('live:4', entries)).toBe('30:4');
  });

  it('returns null for a live key with no assistant entry', () => {
    expect(finishedKey('live:0', [entry(20, 'user')])).toBeNull();
  });

  it('passes a key of a finished entry through', () => {
    expect(finishedKey('10:2', [entry(10, 'assistant')])).toBe('10:2');
  });
});

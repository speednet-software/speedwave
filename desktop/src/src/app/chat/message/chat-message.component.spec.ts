import { describe, it, expect, beforeEach } from 'vitest';
import { ComponentFixture, TestBed } from '@angular/core/testing';
import { ChatMessageComponent } from './chat-message.component';
import type { MessageBlock, NormalizedToolInput } from '../../models/chat';

describe('ChatMessageComponent', () => {
  let component: ChatMessageComponent;
  let fixture: ComponentFixture<ChatMessageComponent>;

  beforeEach(async () => {
    await TestBed.configureTestingModule({
      imports: [ChatMessageComponent],
    }).compileComponents();

    fixture = TestBed.createComponent(ChatMessageComponent);
    component = fixture.componentInstance;
  });

  it('renders text block', () => {
    const blocks: MessageBlock[] = [{ type: 'text', content: 'Hello world' }];
    fixture.componentRef.setInput('blocks', blocks);
    fixture.componentRef.setInput('role', 'assistant');
    fixture.detectChanges();

    const el = fixture.nativeElement as HTMLElement;
    expect(el.textContent).toContain('Hello world');
  });

  it('renders error block', () => {
    const blocks: MessageBlock[] = [{ type: 'error', content: 'Something failed' }];
    fixture.componentRef.setInput('blocks', blocks);
    fixture.componentRef.setInput('role', 'assistant');
    fixture.detectChanges();

    const el = fixture.nativeElement as HTMLElement;
    expect(el.textContent).toContain('Something failed');
    expect(el.querySelector('[data-testid="error-block"]')).not.toBeNull();
  });

  it('renders chip block with the control-chip testid', () => {
    const blocks: MessageBlock[] = [
      { type: 'chip', command: 'model', argument: 'claude-sonnet-5' },
    ];
    fixture.componentRef.setInput('blocks', blocks);
    fixture.componentRef.setInput('role', 'user');
    fixture.detectChanges();

    const el = fixture.nativeElement as HTMLElement;
    const chip = el.querySelector('[data-testid="control-chip"]');
    expect(chip).not.toBeNull();
    expect(chip?.textContent?.trim()).toBe('model -> sonnet-5');
  });

  const tool = (
    id: string,
    name: string,
    input: NormalizedToolInput,
    status: 'running' | 'done' | 'error' = 'done'
  ): MessageBlock => ({
    type: 'tool_use',
    tool:
      status === 'running'
        ? { type: 'tool_use', tool_id: id, tool_name: name, tool_kind: input.kind, input, status }
        : status === 'done'
          ? {
              type: 'tool_use',
              tool_id: id,
              tool_name: name,
              tool_kind: input.kind,
              input,
              status,
              result: '',
              result_is_error: false,
            }
          : {
              type: 'tool_use',
              tool_id: id,
              tool_name: name,
              tool_kind: input.kind,
              input,
              status,
              result: 'boom',
              result_is_error: true,
            },
  });

  const render = (blocks: MessageBlock[], streaming = false): HTMLElement => {
    fixture.componentRef.setInput('blocks', blocks);
    fixture.componentRef.setInput('role', 'assistant');
    fixture.componentRef.setInput('streaming', streaming);
    fixture.detectChanges();
    return fixture.nativeElement as HTMLElement;
  };

  const pills = (el: HTMLElement): HTMLElement[] =>
    Array.from(el.querySelectorAll('[data-testid="work-steps-pill"]'));

  const pillText = (pill: HTMLElement): string =>
    Array.from(pill.querySelectorAll('span'))
      .map((span) => span.textContent?.trim())
      .join(' ');

  it('shows one pill with the step and error counts and the closing text, and no step rows', () => {
    const el = render([
      { type: 'thinking', content: 'hmm', collapsed: true },
      tool('t1', 'Read', { kind: 'read', file_path: '/a.ts' }),
      tool('t2', 'Grep', { kind: 'grep', pattern: 'x' }),
      tool('t3', 'Bash', { kind: 'bash', command: 'make' }, 'error'),
      { type: 'text', content: 'All done' },
    ]);

    expect(pills(el)).toHaveLength(1);
    expect(pillText(pills(el)[0])).toBe('4 steps · 1 error');
    expect(el.querySelector('[data-testid="work-steps-errors"]')?.textContent?.trim()).toBe(
      '1 error'
    );
    expect(el.textContent).toContain('All done');
    expect(el.querySelector('app-tool-block')).toBeNull();
    expect(el.querySelector('app-thinking-block')).toBeNull();
  });

  it('shows a singular step label and no error part for a clean single step', () => {
    const el = render([tool('t1', 'Read', { kind: 'read', file_path: '/a.ts' })]);

    expect(pillText(pills(el)[0])).toBe('1 step');
    expect(el.querySelector('[data-testid="work-steps-errors"]')).toBeNull();
  });

  it('shows one pill below interleaved text, with both texts and no step rows', () => {
    const el = render([
      { type: 'thinking', content: 'hmm', collapsed: true },
      tool('t1', 'Read', { kind: 'read', file_path: '' }),
      { type: 'text', content: 'first text' },
      tool('t2', 'Grep', { kind: 'grep', pattern: '' }),
      tool('t3', 'Bash', { kind: 'bash', command: '' }, 'error'),
      { type: 'text', content: 'last text' },
    ]);

    expect(pills(el).map(pillText)).toEqual(['4 steps · 1 error']);
    expect(pills(el)[0].nextElementSibling).toBeNull();
    expect(el.textContent).toContain('first text');
    expect(el.textContent).toContain('last text');
    expect(el.querySelector('app-tool-block')).toBeNull();
  });

  it('keeps one pill, the last line, when text arrives between steps of a streaming turn', () => {
    const el = render(
      [
        tool('t1', 'Read', { kind: 'read', file_path: '' }),
        { type: 'text', content: 'in between' },
        tool('t2', 'Read', { kind: 'read', file_path: '' }, 'running'),
      ],
      true
    );

    expect(pills(el)).toHaveLength(1);
    expect(pills(el)[0].nextElementSibling).toBeNull();
  });

  it('keeps error, ask_user, permission and chip blocks in the chat without a second pill', () => {
    const el = render([
      tool('t1', 'Read', { kind: 'read', file_path: '' }),
      { type: 'error', content: 'turn failed' },
      tool('t2', 'Read', { kind: 'read', file_path: '' }),
      { type: 'chip', command: 'model', argument: 'claude-sonnet-5' },
      { type: 'permission_prompt', command: 'ls' },
      {
        type: 'ask_user',
        question: {
          tool_id: 'q',
          questions: [{ question: 'q?', header: '', options: [], multi_select: false }],
          current_index: 0,
          answers: [null],
        },
      },
      tool('t3', 'Read', { kind: 'read', file_path: '' }),
    ]);

    expect(pills(el).map(pillText)).toEqual(['3 steps']);
    expect(el.querySelector('[data-testid="error-block"]')).not.toBeNull();
    expect(el.querySelector('[data-testid="control-chip"]')).not.toBeNull();
    expect(el.querySelector('app-permission-prompt')).not.toBeNull();
    expect(el.querySelector('app-ask-user-block')).not.toBeNull();
  });

  it('shows no pill for a turn without steps', () => {
    expect(pills(render([{ type: 'text', content: 'just text' }]))).toHaveLength(0);
  });

  it('shows a spinner and "working… · step N" on the pill of a streaming turn', () => {
    const el = render(
      [
        tool('t1', 'Read', { kind: 'read', file_path: '/a.ts' }),
        tool('t2', 'Bash', { kind: 'bash', command: 'make test-angular' }, 'running'),
      ],
      true
    );

    const pill = pills(el)[0];
    expect(pill.getAttribute('data-running')).toBe('true');
    expect(pill.querySelector('app-spin-icon')).not.toBeNull();
    expect(pillText(pill)).toBe('working… · step 2');
  });

  it('counts a thinking step in "working… · step N" and names no step', () => {
    const el = render([{ type: 'thinking', content: 'hmm', collapsed: false }], true);

    expect(pillText(pills(el)[0])).toBe('working… · step 1');
  });

  it('keeps the same pill element when another step arrives', () => {
    const blocks: MessageBlock[] = [tool('t1', 'Read', { kind: 'read', file_path: '' }, 'running')];
    const before = pills(render(blocks, true))[0];

    const after = pills(
      render(
        [
          tool('t1', 'Read', { kind: 'read', file_path: '' }),
          { type: 'text', content: 'x' },
          tool('t2', 'Read', { kind: 'read', file_path: '' }),
        ],
        true
      )
    )[0];

    expect(after).toBe(before);
    expect(pillText(after)).toBe('working… · step 2');
  });

  it('shows the finished label when the turn ends, also an interrupted one', () => {
    const blocks: MessageBlock[] = [
      tool('t1', 'Read', { kind: 'read', file_path: '' }),
      tool('t2', 'Bash', { kind: 'bash', command: '' }, 'error'),
    ];
    const el = render(blocks, true);
    expect(pillText(pills(el)[0])).toBe('working… · step 2');

    render(blocks, false);

    expect(pillText(pills(el)[0])).toBe('2 steps · 1 error');
    expect(pills(el)[0].querySelector('app-spin-icon')).toBeNull();
  });

  it('shows a finished pill, without spinner, for an entry loaded from history', () => {
    fixture.componentRef.setInput('entry', {
      role: 'assistant',
      blocks: [tool('t1', 'Read', { kind: 'read', file_path: '' })],
      timestamp: 5,
    });
    const el = render([tool('t1', 'Read', { kind: 'read', file_path: '' })]);

    expect(pills(el)).toHaveLength(1);
    expect(pills(el)[0].hasAttribute('data-running')).toBe(false);
    expect(pills(el)[0].querySelector('app-spin-icon')).toBeNull();
  });

  it('hides the message-level cursor while the message has a pill', () => {
    const el = render([tool('t1', 'Read', { kind: 'read', file_path: '' }, 'running')], true);

    expect(pills(el)).toHaveLength(1);
    expect(el.querySelector('[data-testid="cursor"]')).toBeNull();
  });

  it('emits the group when the pill is clicked', () => {
    const opened: number[] = [];
    component.stepsOpened.subscribe((g) => opened.push(g.stepCount));
    const el = render([
      { type: 'text', content: 'a' },
      tool('t1', 'Read', { kind: 'read', file_path: '' }),
    ]);

    pills(el)[0].click();

    expect(opened).toEqual([1]);
  });

  it('dispatches to app-user-message when role is user', () => {
    fixture.componentRef.setInput('blocks', [{ type: 'text', content: 'hi' }]);
    fixture.componentRef.setInput('role', 'user');
    fixture.detectChanges();

    const msg = fixture.nativeElement.querySelector('[data-testid="chat-message"]');
    expect(msg?.getAttribute('data-role')).toBe('user');
    const userMsg = fixture.nativeElement.querySelector('app-user-message');
    expect(userMsg).not.toBeNull();
    expect(fixture.nativeElement.textContent).toContain('hi');
    expect(fixture.nativeElement.querySelector('.bg-sw-bg-dark')).toBeNull();
    expect(fixture.nativeElement.querySelector('.max-w-\\[85\\%\\]')).toBeNull();
  });

  it('forwards editedAt to app-user-message (timestamp header was removed)', () => {
    fixture.componentRef.setInput('blocks', [{ type: 'text', content: 'hi' }]);
    fixture.componentRef.setInput('role', 'user');
    fixture.componentRef.setInput('editedAt', 1_700_000_000_000);
    const ts = new Date(2026, 3, 25, 9, 30, 0, 0).getTime();
    fixture.componentRef.setInput('timestamp', ts);
    fixture.detectChanges();

    const edited = fixture.nativeElement.querySelector('[data-testid="user-message-edited"]');
    expect(edited).not.toBeNull();
    const time = fixture.nativeElement.querySelector('[data-testid="user-message-time"]');
    expect(time).toBeNull();
  });

  it('host stretches messages full-width (terminal-minimal: no role-based alignment)', () => {
    fixture.componentRef.setInput('blocks', [{ type: 'text', content: 'ok' }]);
    fixture.componentRef.setInput('role', 'user');
    fixture.detectChanges();

    const host = fixture.nativeElement as HTMLElement;
    expect(host.classList.contains('items-stretch')).toBe(true);
    expect(host.classList.contains('items-end')).toBe(false);
    expect(host.classList.contains('items-start')).toBe(false);
  });

  it('assistant host also stretches messages full-width', () => {
    fixture.componentRef.setInput('blocks', [{ type: 'text', content: 'hello' }]);
    fixture.componentRef.setInput('role', 'assistant');
    fixture.detectChanges();

    const host = fixture.nativeElement as HTMLElement;
    expect(host.classList.contains('items-stretch')).toBe(true);
    expect(host.classList.contains('items-end')).toBe(false);
    expect(host.classList.contains('items-start')).toBe(false);
  });

  it('user role dispatches to <app-user-message> (terminal-minimal: no bubble)', () => {
    fixture.componentRef.setInput('blocks', [{ type: 'text', content: 'ok' }]);
    fixture.componentRef.setInput('role', 'user');
    fixture.detectChanges();

    expect(fixture.nativeElement.querySelector('app-user-message')).not.toBeNull();
  });

  it('assistant role renders without a bubble (terminal-minimal: plain article)', () => {
    fixture.componentRef.setInput('blocks', [{ type: 'text', content: 'ok' }]);
    fixture.componentRef.setInput('role', 'assistant');
    fixture.detectChanges();

    const article = fixture.nativeElement.querySelector(
      '[data-testid="chat-message"]'
    ) as HTMLElement;
    expect(article).not.toBeNull();
    expect(article.classList.contains('max-w-[85%]')).toBe(false);
    expect(article.classList.contains('rounded-lg')).toBe(false);
    expect(article.classList.contains('bg-sw-bg-dark')).toBe(false);
  });

  it('shows the block-level cursor when streaming and last block is NOT text', () => {
    fixture.componentRef.setInput('blocks', [
      { type: 'chip', command: 'model', argument: 'claude-sonnet-5' },
    ]);
    fixture.componentRef.setInput('role', 'assistant');
    fixture.componentRef.setInput('streaming', true);
    fixture.detectChanges();

    const cursor = fixture.nativeElement.querySelector('[data-testid="cursor"]');
    expect(cursor).not.toBeNull();
  });

  it('hides the block-level cursor when streaming and last block IS text (per-block caret takes over)', () => {
    fixture.componentRef.setInput('blocks', [{ type: 'text', content: 'partial...' }]);
    fixture.componentRef.setInput('role', 'assistant');
    fixture.componentRef.setInput('streaming', true);
    fixture.detectChanges();

    expect(fixture.nativeElement.querySelector('[data-testid="cursor"]')).toBeNull();
    expect(fixture.nativeElement.querySelector('[data-testid="streaming-caret"]')).not.toBeNull();
  });

  it('does not show cursor when not streaming', () => {
    fixture.componentRef.setInput('blocks', [{ type: 'text', content: 'done' }]);
    fixture.componentRef.setInput('role', 'assistant');
    fixture.componentRef.setInput('streaming', false);
    fixture.detectChanges();

    const cursor = fixture.nativeElement.querySelector('[data-testid="cursor"]');
    expect(cursor).toBeNull();
  });

  it('renders ask_user block with question', () => {
    const blocks: MessageBlock[] = [
      {
        type: 'ask_user',
        question: {
          tool_id: 'toolu_ask1',
          questions: [
            {
              question: 'Pick a fruit',
              header: 'Fruits',
              options: [
                { label: 'Apple', value: 'apple' },
                { label: 'Banana', value: 'banana' },
              ],
              multi_select: false,
            },
          ],
          current_index: 0,
          answers: [null],
        },
      },
    ];
    fixture.componentRef.setInput('blocks', blocks);
    fixture.componentRef.setInput('role', 'assistant');
    fixture.detectChanges();

    const el = fixture.nativeElement as HTMLElement;
    expect(el.querySelector('[data-testid="ask-user-block"]')).not.toBeNull();
    expect(el.textContent).toContain('Pick a fruit');
  });

  it('renders permission_prompt block', () => {
    fixture.componentRef.setInput('blocks', [
      { type: 'permission_prompt', command: 'rm -rf /tmp' },
    ]);
    fixture.detectChanges();
    expect(fixture.nativeElement.querySelector('[data-testid="permission-prompt"]')).not.toBeNull();
  });

  it('emits permissionDecided when child emits decided', () => {
    let emitted:
      { blockIndex: number; decision: 'allow_once' | 'allow_always' | 'deny' } | undefined;
    component.permissionDecided.subscribe(
      (evt: { blockIndex: number; decision: 'allow_once' | 'allow_always' | 'deny' }) => {
        emitted = evt;
      }
    );
    fixture.componentRef.setInput('blocks', [
      { type: 'permission_prompt', command: 'rm -rf /tmp' },
    ]);
    fixture.detectChanges();
    const allowOnce = fixture.nativeElement.querySelector(
      '[data-testid="permission-allow-once"]'
    ) as HTMLButtonElement;
    allowOnce.click();
    expect(emitted).toEqual({ blockIndex: 0, decision: 'allow_once' });
  });

  it('emits questionAnswered when ask_user child emits answered', () => {
    const blocks: MessageBlock[] = [
      {
        type: 'ask_user',
        question: {
          tool_id: 'toolu_ask1',
          questions: [
            {
              question: 'Pick one',
              header: '',
              options: [{ label: 'A', value: 'a' }],
              multi_select: false,
            },
          ],
          current_index: 0,
          answers: [null],
        },
      },
    ];
    fixture.componentRef.setInput('blocks', blocks);
    fixture.componentRef.setInput('role', 'assistant');
    fixture.detectChanges();

    let emitted: { toolId: string; questionIdx: number; value: string } | null = null;
    component.questionAnswered.subscribe((e) => (emitted = e));

    const el = fixture.nativeElement as HTMLElement;
    const optionBtn = el.querySelector(
      '[data-testid="ask-option-btn"]'
    ) as HTMLButtonElement | null;
    const sendBtn = el.querySelector('[data-testid="ask-send-btn"]') as HTMLButtonElement | null;
    expect(optionBtn).not.toBeNull();
    expect(sendBtn).not.toBeNull();
    optionBtn?.click();
    fixture.detectChanges();
    sendBtn?.click();

    expect(emitted).toEqual({ toolId: 'toolu_ask1', questionIdx: 0, value: 'A' });
  });
});

import { describe, it, expect } from 'vitest';
import { bodyBlocks, footerBlock } from './message-blocks.js';

const richText = (...elements: unknown[]) => [{ type: 'rich_text', elements }];
const section = (...elements: unknown[]) => ({ type: 'rich_text_section', elements });
const text = (value: string, style?: Record<string, boolean>) => ({
  type: 'text',
  text: value,
  ...(style ? { style } : {}),
});

describe('bodyBlocks rich_text', () => {
  const convert = (message: string) => bodyBlocks(message, 'rich_text');

  it('turns a plain line into one rich_text section', () => {
    expect(convert('Hej, zaraz kogoś wyznaczę.')).toEqual(
      richText(section(text('Hej, zaraz kogoś wyznaczę.')))
    );
  });

  it('keeps line breaks and blank lines of a paragraph', () => {
    expect(convert('one\ntwo\n\nthree')).toEqual(richText(section(text('one\ntwo\n\nthree'))));
  });

  it('returns no blocks for an empty message', () => {
    expect(convert('')).toEqual([]);
    expect(convert(' \n ')).toEqual([]);
  });

  it.each([
    ['*bold*', { bold: true }],
    ['_italic_', { italic: true }],
    ['~strike~', { strike: true }],
  ])('styles %s', (input, style) => {
    expect(convert(`a ${input} b`)).toEqual(
      richText(section(text('a '), text(input.slice(1, -1), style), text(' b')))
    );
  });

  it('nests styles', () => {
    expect(convert('*bold _both_*')).toEqual(
      richText(section(text('bold ', { bold: true }), text('both', { bold: true, italic: true })))
    );
  });

  it('does not style inside words', () => {
    expect(convert('snake_case_name and 2*3*4')).toEqual(
      richText(section(text('snake_case_name and 2*3*4')))
    );
  });

  it('renders inline code', () => {
    expect(convert('run `npm test` now')).toEqual(
      richText(section(text('run '), text('npm test', { code: true }), text(' now')))
    );
  });

  it('keeps formatting characters inside inline code literal', () => {
    expect(convert('`*x*`')).toEqual(richText(section(text('*x*', { code: true }))));
  });

  it('renders links with and without a label', () => {
    expect(convert('<https://a.test|site> and <https://b.test>')).toEqual(
      richText(
        section({ type: 'link', url: 'https://a.test', text: 'site' }, text(' and '), {
          type: 'link',
          url: 'https://b.test',
        })
      )
    );
  });

  it('styles a link', () => {
    expect(convert('*<https://a.test|site>*')).toEqual(
      richText(
        section({ type: 'link', url: 'https://a.test', text: 'site', style: { bold: true } })
      )
    );
  });

  it('renders user, channel and broadcast mentions', () => {
    expect(
      convert('<@U123> <@U456|anna> <#C123|general> <#C789> <!here> <!channel> <!everyone>')
    ).toEqual(
      richText(
        section(
          { type: 'user', user_id: 'U123' },
          text(' '),
          { type: 'user', user_id: 'U456' },
          text(' '),
          { type: 'channel', channel_id: 'C123' },
          text(' '),
          { type: 'channel', channel_id: 'C789' },
          text(' '),
          { type: 'broadcast', range: 'here' },
          text(' '),
          { type: 'broadcast', range: 'channel' },
          text(' '),
          { type: 'broadcast', range: 'everyone' }
        )
      )
    );
  });

  it('leaves unknown angle tokens as text', () => {
    expect(convert('<!subteam^S1|@team> and <>')).toEqual(
      richText(section(text('<!subteam^S1|@team> and <>')))
    );
  });

  it('renders emoji and ignores clock times', () => {
    expect(convert(':tada: at 10:30:45')).toEqual(
      richText(section({ type: 'emoji', name: 'tada' }, text(' at 10:30:45')))
    );
  });

  it('decodes Slack entities in text', () => {
    expect(convert('a &lt; b &amp;&amp; c &gt; d')).toEqual(
      richText(section(text('a < b && c > d')))
    );
  });

  it('renders a code block and keeps its content literal', () => {
    expect(convert('before\n```js\nconst a = *1*;\n<b>\n```\nafter')).toEqual(
      richText(
        section(text('before')),
        { type: 'rich_text_preformatted', elements: [text('const a = *1*;\n<b>')] },
        section(text('after'))
      )
    );
  });

  it('closes an unterminated code block at the end', () => {
    expect(convert('```\nx')).toEqual(
      richText({ type: 'rich_text_preformatted', elements: [text('x')] })
    );
  });

  it('renders a quote over consecutive lines with inline formatting', () => {
    expect(convert('> one *two*\n>three\nafter')).toEqual(
      richText(
        {
          type: 'rich_text_quote',
          elements: [text('one '), text('two', { bold: true }), text('\nthree')],
        },
        section(text('after'))
      )
    );
  });

  it('renders bullet and ordered lists as separate lists', () => {
    expect(convert('intro\n- one\n• two *b*\n* three\n1. first\n2. second\noutro')).toEqual(
      richText(
        section(text('intro')),
        {
          type: 'rich_text_list',
          style: 'bullet',
          elements: [
            section(text('one')),
            section(text('two '), text('b', { bold: true })),
            section(text('three')),
          ],
        },
        {
          type: 'rich_text_list',
          style: 'ordered',
          elements: [section(text('first')), section(text('second'))],
        },
        section(text('outro'))
      )
    );
  });

  it('starts a new list after a blank line and drops the blank paragraph', () => {
    expect(convert('- a\n\n- b')).toEqual(
      richText(
        { type: 'rich_text_list', style: 'bullet', elements: [section(text('a'))] },
        { type: 'rich_text_list', style: 'bullet', elements: [section(text('b'))] }
      )
    );
  });

  it('does not take bold at line start for a bullet', () => {
    expect(convert('*bold* first')).toEqual(
      richText(section(text('bold', { bold: true }), text(' first')))
    );
  });
});

describe('bodyBlocks section', () => {
  const convert = (message: string) => bodyBlocks(message, 'section');
  const mrkdwnSection = (value: string) => ({
    type: 'section',
    text: { type: 'mrkdwn', text: value },
  });

  it('passes the mrkdwn through in one section', () => {
    expect(convert('*bold* <@U1>')).toEqual([mrkdwnSection('*bold* <@U1>')]);
  });

  it('splits a long message on line breaks into sections of at most 3000 characters', () => {
    const line = 'x'.repeat(1000);
    const blocks = convert([line, line, line, line].join('\n'));
    expect(blocks).toEqual([
      mrkdwnSection([line, line].join('\n')),
      mrkdwnSection([line, line].join('\n')),
    ]);
  });

  it('cuts a single line longer than 3000 characters', () => {
    const blocks = convert('y'.repeat(6500));
    expect(blocks).toEqual([
      mrkdwnSection('y'.repeat(3000)),
      mrkdwnSection('y'.repeat(3000)),
      mrkdwnSection('y'.repeat(500)),
    ]);
  });

  it('returns no section for an empty message', () => {
    expect(convert('')).toEqual([]);
  });
});

describe('bodyBlocks markdown', () => {
  const convert = (message: string) => bodyBlocks(message, 'markdown');
  const markdown = (value: string) => [{ type: 'markdown', text: value }];

  it('converts Slack mrkdwn styles to markdown', () => {
    expect(convert('*b* _i_ ~s~ `c` *_bi_*')).toEqual(markdown('**b** _i_ ~~s~~ `c` **_bi_**'));
  });

  it('converts links and keeps mentions, emoji and broadcasts', () => {
    expect(
      convert('<https://a.test|site> <https://b.test> <@U1> <#C1|x> <!here> :tada: a &lt; b')
    ).toEqual(markdown('[site](https://a.test) https://b.test <@U1> <#C1> <!here> :tada: a < b'));
  });

  it('renders code blocks, quotes and lists as blocks separated by blank lines', () => {
    expect(convert('intro\n```\ncode\n```\n> q1\n> q2\n- a\n- b\n1. c\n2. d')).toEqual(
      markdown('intro\n\n```\ncode\n```\n\n> q1\n> q2\n\n- a\n- b\n\n1. c\n2. d')
    );
  });

  it('returns no block for an empty message', () => {
    expect(convert('')).toEqual([]);
  });
});

describe('footerBlock', () => {
  it('is a context block with the grey footer text', () => {
    expect(footerBlock()).toEqual({
      type: 'context',
      elements: [{ type: 'mrkdwn', text: '*Sent using* Speedwave' }],
    });
  });
});

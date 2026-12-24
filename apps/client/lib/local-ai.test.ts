import { describe, expect, it, vi } from 'vitest';
import * as device from './local-ai';
import {
  actions,
  connectAssistant,
  defaultAction,
  replyActions,
  threadActions,
  writingActions,
} from './ai-actions';
import type { ParsedMessage } from '@emayl/contract';
import {
  cleanSubjectLine,
  contextFor,
  draftFields,
  localAI,
  summaryExcerpts,
  textDoc,
} from './local-ai';

describe('AI draft fields', () => {
  it.each(["Hi [Sender's Name],", 'Hi [Name],', 'Hi Sam,', 'Hi Sam Reed,'])(
    'addresses the actual recipient instead of %s', (greeting) => {
      const text = 'Subject: Follow-up\n\n' + greeting + '\n\nAny update?\n\nThanks,\n[Your Name]';
      expect(draftFields(text, 'Re: Ali?', true, 'Aman Kakde')).toEqual({
        body: 'Hi Aman,\n\nAny update?\n\nThanks,',
      });
    },
  );
  it('uses a neutral greeting for an address without a name and preserves quotes', () => {
    expect(draftFields('Hi Ali,\n\nAny update?\n> Hi Ali,', '', true, 'person@example.org'))
      .toEqual({ body: 'Hi,\n\nAny update?\n> Hi Ali,' });
  });
  it('keeps the latest excerpts without the repeated quoted history', () => {
    expect(summaryExcerpts('Topic\n\nOriginal\n\n———\n\nRe: Topic\n\nUpdate\nOn Tuesday, A wrote:\n> Original'))
      .toEqual(['Re: Topic Update', 'Topic Original']);
  });
  it('routes the Polish subject separately and keeps paragraph breaks', () => {
    expect(draftFields('Subject: Meeting Tomorrow Night at 5 PM\n\nHi there,\n\nThanks!', '', false))
      .toEqual({ subject: 'Meeting Tomorrow Night at 5 PM', body: 'Hi there,\n\nThanks!' });
  });
  it('keeps existing and reply subjects', () => {
    const result = '  \r\n**Subject:** New title\r\n\r\nHello';
    expect(draftFields(result, 'My title', false)).toEqual({ body: 'Hello' });
    expect(draftFields(result, '', true)).toEqual({ body: 'Hello' });
  });
  it('leaves quoted headers alone and never clears the body for a subject alone', () => {
    const body = 'Thanks!\n\nSubject: Quoted';
    expect(draftFields(body, '', false)).toEqual({ body });
    expect(draftFields('SUBJECT: Update', '', false)).toEqual({ subject: 'Update' });
  });
  it.each([
    ['Re: Follow-up', 'Follow-up'],
    ['RE: Team lunch on Friday', 'Team lunch on Friday'],
    ['Fwd: Contract draft', 'Contract draft'],
    ['**Re:** Budget review', 'Budget review'],
    ['# Follow-up', 'Follow-up'],
    ['## Subject: Planning', 'Planning'],
    ['> Subject: Quoted title', 'Quoted title'],
    ['"Re: Lunch"', 'Lunch'],
    ['Subject:\nPlanning meeting', 'Planning meeting'],
    ['\n\nSubject: After blanks', 'After blanks'],
    ['**Subject:** Bold title.', 'Bold title'],
  ])('extracts leading subject line %j from a new draft body', (first, candidate) => {
    expect(draftFields(first + '\n\nHello there', '', false)).toEqual({
      subject: candidate,
      body: 'Hello there',
    });
  });
  it.each(['Re: Follow-up', 'RE: Follow-up', 'Fwd: Follow-up', '# Follow-up', 'Subject: Follow-up'])(
    'never lets a leading %j subject line into a reply body or subject',
    (first) => {
      expect(draftFields(first + '\n\nThanks for this', 'Re: Original', true, 'Aman Kakde')).toEqual({
        body: 'Hi Aman,\n\nThanks for this',
      });
    },
  );
  it('finds a subject line after a greeting', () => {
    expect(draftFields('Hi Aman,\nSubject: Update\n\nBody text', '', false)).toEqual({
      subject: 'Update',
      body: 'Hi Aman,\n\nBody text',
    });
  });
  it('keeps an existing subject and drops the model subject line', () => {
    expect(draftFields('Re: New\n\nBody', 'Keep me', false)).toEqual({ body: 'Body' });
  });
  it('cleans markdown emphasis, headings, bullets and links deterministically', () => {
    const text =
      'Subject: Update\n\nHello **Aman**,\n\nPlease see [the report](https://example.com/r) and `code`.\n\n- First *point*\n* Second point\n\n## Wrap up\n\n---\n\n2 * 3 = 6 and my_var stays.';
    expect(draftFields(text, '', false)).toEqual({
      subject: 'Update',
      body: 'Hello Aman,\n\nPlease see the report (https://example.com/r) and code.\n\n• First point\n• Second point\n\nWrap up\n\n2 * 3 = 6 and my_var stays.',
    });
  });
  it('removes sign-off and inline placeholders without touching ordinary brackets', () => {
    expect(
      draftFields('Hi [Name],\n\nCall me at [your phone number].\n\nThanks,\n[Your Full Name]', '', false),
    ).toEqual({ body: 'Hi,\n\nCall me at [your phone number].\n\nThanks,', subject: undefined });
    expect(draftFields('See [sic] and [1] here.\nYour Name', '', false)).toEqual({
      body: 'See [sic] and [1] here.',
    });
  });
  it('does not replace generic greetings or titles in replies', () => {
    expect(draftFields('Hi there,\n\nThanks', '', true, 'Aman Kakde')).toEqual({
      body: 'Hi there,\n\nThanks',
    });
    expect(draftFields('**Hi Ali,**\n\nThanks', '', true, '"Aman Kakde" <aman@example.com>')).toEqual({
      body: 'Hi Aman,\n\nThanks',
    });
    expect(draftFields('Hi Dr. Smith,\n\nThanks', '', true, 'Smith, Aman')).toEqual({
      body: 'Hi Aman,\n\nThanks',
    });
  });
  it('leaves non-English text untouched apart from markdown markers', () => {
    expect(draftFields('**Bonjour Zoë,**\n\nRéunion à 15h — merci !', '', false)).toEqual({
      body: 'Bonjour Zoë,\n\nRéunion à 15h — merci !',
    });
    expect(draftFields('こんにちは。会議は金曜日です。', '', false)).toEqual({
      body: 'こんにちは。会議は金曜日です。',
    });
  });
  it('cuts summary excerpts at a word boundary', () => {
    const long = 'word '.repeat(70).trim();
    const [excerpt] = summaryExcerpts(long);
    expect(excerpt.endsWith('…')).toBe(true);
    expect(excerpt.slice(0, -1).endsWith('word')).toBe(true);
    expect(excerpt.length).toBeLessThanOrEqual(281);
  });
});

describe('subject-only results', () => {
  it.each([
    ['"Meeting tomorrow."', 'Meeting tomorrow'],
    ['Re: Meeting tomorrow', 'Meeting tomorrow'],
    ['**Subject:** Planning.', 'Planning'],
    ['# Update', 'Update'],
    ['Subject:\nQuarterly plan\n\nBody ignored', 'Quarterly plan'],
    ['  Fwd:   Team lunch  ', 'Team lunch'],
    ['“Réunion demain.”', 'Réunion demain'],
  ])('cleans %j', (input, expected) => {
    expect(cleanSubjectLine(input)).toBe(expected);
  });
});

describe('device AI', () => {
  it('excludes other drafts, headers, recipients and attachment material', () => {
    const mail = {
      subject: 'Budget',
      decodedBody: 'Approved for Friday',
      body: 'raw',
      bcc: [{ email: 'hidden@example.com' }],
      attachments: [{ filename: 'private.pdf', body: 'hidden bytes' }],
    } as ParsedMessage;
    expect(contextFor([mail, { ...mail, isDraft: true, decodedBody: 'unsent' }])).toBe(
      'Budget\n\nApproved for Friday',
    );
  });
  it('strips HTML from decodedBody when mail.get has cleared processedHtml', () => {
    const mail = {
      subject: 'Budget',
      decodedBody:
        '<style>.x{display:none}</style><p>Approved <b>for Friday</b></p><script>hidden()</script>',
      processedHtml: '',
      body: 'raw',
    } as ParsedMessage;
    expect(contextFor([mail])).toBe('Budget\n\nApproved for Friday');
  });
  it('keeps returned markup inert and preserves blank lines', () => {
    const result = textDoc('<a href="https://example.com">link</a>\r\n\nDone');
    expect(result.content).toHaveLength(3);
    expect(result.content[0]?.content).toEqual([
      { type: 'text', text: '<a href="https://example.com">link</a>' },
    ]);
    expect(result.content[1]?.content).toEqual([]);
  });
  it('does not send requests from an ordinary browser', async () => {
    await expect(localAI({ action: 'status' })).rejects.toMatch(/desktop app/);
  });
});

describe('AI button defaults', () => {
  it('keeps user choices scoped to replies or edits', () => {
    expect(defaultAction('brief', replyActions)).toBe('brief');
    expect(defaultAction('shorten', writingActions)).toBe('shorten');
    expect(defaultAction('ask', replyActions)).toBe('ask');
    expect(defaultAction('polish', replyActions)).toBe('reply');
    expect(defaultAction('reply', writingActions)).toBe('polish');
  });
});

describe('thread AI shortcuts', () => {
  it('defaults to a summary and keeps reply and writing defaults independent', () => {
    expect(defaultAction('reply', threadActions)).toBe('summarize');
    expect(defaultAction('tasks', threadActions)).toBe('tasks');
    expect(defaultAction('suggest', threadActions)).toBe('suggest');
    expect(defaultAction('summarize', replyActions)).toBe('reply');
    expect(defaultAction('tasks', writingActions)).toBe('polish');
  });

  it('leaves Ask AI in review mode and gives every quick action a prompt', () => {
    expect(defaultAction('ask', threadActions)).toBe('ask');
    expect(threadActions.filter((key) => !actions[key][1])).toEqual(['ask']);
  });
});

describe('assistant connection', () => {
  const provider = { id: 'fixture', model: 'test', provider: 'openai' } as const;

  it('starts only the current quick action even when the first panel closes during lookup', async () => {
    const lookup = vi.spyOn(device, 'localAI').mockResolvedValue(provider);
    try {
      const run = vi.fn();
      const closed = connectAssistant('summarize', 'text', vi.fn(), run, vi.fn());
      closed();
      connectAssistant('tasks', 'text', vi.fn(), run, vi.fn());
      await Promise.resolve();
      expect(run).toHaveBeenCalledExactlyOnceWith(provider);
    } finally {
      lookup.mockRestore();
    }
  });

  it('does not run on a custom question, missing text or missing connection', async () => {
    const lookup = vi.spyOn(device, 'localAI').mockResolvedValue(provider);
    try {
      const run = vi.fn();
      const fail = vi.fn();
      connectAssistant('ask', 'text', vi.fn(), run, fail);
      connectAssistant('summarize', ' ', vi.fn(), run, fail);
      lookup.mockResolvedValueOnce(null);
      connectAssistant('suggest', 'text', vi.fn(), run, fail);
      await Promise.resolve();
      expect(run).not.toHaveBeenCalled();
      expect(fail).toHaveBeenCalledOnce();
    } finally {
      lookup.mockRestore();
    }
  });
});

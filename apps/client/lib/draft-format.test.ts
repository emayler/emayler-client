import { describe, expect, it } from 'vitest';
import { draftFields, recipientGreeting } from './local-ai';
import { splitSentences } from './draft-format';

const MAKE =
  'Hi\n\nI appreciate the thoughts shared, especially around the operational aspects of AI deployment. ' +
  "It's clear there's a lot to consider when ensuring ownership and accountability for these tools. " +
  'The idea of having multiple models or scaling ad spend raises important questions about efficiency and strategy. ' +
  'I find the emphasis on ownership particularly relevant, as it impacts how decisions are made across teams. ' +
  'The discussion on why a single model might not suffice aligns well with broader trends in technical development. ' +
  'I also recognize the value in rethinking ad expenditure through a more structured lens. ' +
  'Thank you for prompting these reflections. ' +
  "It's a complex area, but I'm happy to explore further angles if needed. Best regards";

const MAKE_FORMATTED = [
  'Hi Acme team,',
  'I appreciate the thoughts shared, especially around the operational aspects of AI deployment. ' +
    "It's clear there's a lot to consider when ensuring ownership and accountability for these tools. " +
    'The idea of having multiple models or scaling ad spend raises important questions about efficiency and strategy.',
  'I find the emphasis on ownership particularly relevant, as it impacts how decisions are made across teams. ' +
    'The discussion on why a single model might not suffice aligns well with broader trends in technical development. ' +
    'I also recognize the value in rethinking ad expenditure through a more structured lens.',
  "Thank you for prompting these reflections. It's a complex area, but I'm happy to explore further angles if needed.",
  'Best regards,\nSam Reed',
].join('\n\n');

const body = (text: string, recipient?: string, sender?: string, reply = true) =>
  draftFields(text, '', reply, recipient, sender).body;

describe('draft shape', () => {
  it('normalises the Make newsletter reply: greeting, paragraphs, sign-off and name', () => {
    expect(body(MAKE, 'Acme <noreply@acme.example>', 'Sam Reed')).toBe(MAKE_FORMATTED);
  });
  it('without a known sender keeps the sign-off alone, with its comma', () => {
    expect(body(MAKE, 'Acme <noreply@acme.example>')).toBe(MAKE_FORMATTED.replace('Best regards,\nSam Reed', 'Best regards,'));
  });
  it('is idempotent: well-formed text passes through unchanged', () => {
    expect(body(MAKE_FORMATTED, 'Acme <noreply@acme.example>', 'Sam Reed')).toBe(MAKE_FORMATTED);
    const ok = 'Hi Jordan,\n\nThanks for the invite. Friday works for me.\n\nBest,\nSam Reed';
    expect(body(ok, 'Jordan Lavoie <jordan@example.com>', 'Sam Reed')).toBe(ok);
  });
  it('the earlier example: five short paragraphs ending in a bare Best regards', () => {
    const text =
      'I reviewed the screenshot you shared, and it confirms how Gemini presented the information.\n\nThe documentation shows a direct link to our published content.\n\nIt’s a useful insight, and I’m happy to discuss the implications further.\n\nThank you for bringing this up.\n\nBest regards';
    expect(body(text, 'Newsdesk Team <news@newsdesk.example>', 'Sam Reed')).toBe(
      'Hi Newsdesk team,\n\n' +
        'I reviewed the screenshot you shared, and it confirms how Gemini presented the information.\n\n' +
        'The documentation shows a direct link to our published content.\n\n' +
        'It’s a useful insight, and I’m happy to discuss the implications further.\n\n' +
        'Thank you for bringing this up.\n\nBest regards,\nSam Reed',
    );
  });
  it('moves an own-line sign-off to its paragraph and swaps a placeholder name for the sender', () => {
    expect(body('Hi Jordan,\n\nSee you Friday.\n\nCheers\n[Your Name]', 'Jordan Lavoie <jordan@example.com>', 'Sam Reed')).toBe(
      'Hi Jordan,\n\nSee you Friday.\n\nCheers,\nSam Reed',
    );
    expect(body('Hi Jordan,\n\nSee you Friday.\nThanks,\nSam', 'Jordan Lavoie <jordan@example.com>', 'Sam Reed')).toBe(
      'Hi Jordan,\n\nSee you Friday.\n\nThanks,\nSam Reed',
    );
  });
  it('splits an inline sign-off after a sentence', () => {
    expect(body('Hi Jordan,\n\nSee you Friday. Kind regards', 'Jordan <jordan@example.com>', 'Sam Reed')).toBe(
      'Hi Jordan,\n\nSee you Friday.\n\nKind regards,\nSam Reed',
    );
  });
  it('knows French, Spanish and German sign-offs and leaves the language alone', () => {
    expect(body('Bonjour Jordan,\n\nMerci pour votre message. À vendredi.\n\nCordialement', 'Jordan <jordan@example.com>', 'Sam Reed')).toBe(
      'Bonjour Jordan,\n\nMerci pour votre message. À vendredi.\n\nCordialement,\nSam Reed',
    );
    expect(body('Hola Jordan,\n\nNos vemos el viernes. Saludos', 'Jordan <jordan@example.com>')).toBe(
      'Hola Jordan,\n\nNos vemos el viernes.\n\nSaludos,',
    );
    expect(body('Hallo Jordan,\n\nBis Freitag.\n\nMit freundlichen Grüßen', 'Jordan <jordan@example.com>', 'Sam Reed')).toBe(
      'Hallo Jordan,\n\nBis Freitag.\n\nMit freundlichen Grüßen,\nSam Reed',
    );
  });
  it('does not add a greeting to French text', () => {
    expect(body('Merci pour votre message et à bientôt dans les locaux.', 'Jordan <jordan@example.com>')).toBe(
      'Merci pour votre message et à bientôt dans les locaux.',
    );
  });
  it('adds a greeting to a one-liner but never invents a sign-off for it', () => {
    expect(body('Friday works for me.', 'Jordan Lavoie <jordan@example.com>', 'Sam Reed')).toBe(
      'Hi Jordan,\n\nFriday works for me.',
    );
    expect(body('Thanks!', 'Jordan <jordan@example.com>', 'Sam Reed')).toBe('Hi Jordan,\n\nThanks!');
  });
  it('fills a bare greeting with the person or team name', () => {
    expect(body('Hi\n\nFriday works.', 'Jordan Lavoie <jordan@example.com>')).toBe('Hi Jordan,\n\nFriday works.');
    expect(body('Hi\n\nFriday works.', 'Acme <noreply@acme.example>')).toBe('Hi Acme team,\n\nFriday works.');
    expect(body('Hi,\n\nFriday works.', 'person@example.org')).toBe('Hi,\n\nFriday works.');
  });
  it('splits an inline greeting onto its own line', () => {
    expect(body('Hi Jordan, thanks for the invite. Friday works.', 'Jordan <jordan@example.com>')).toBe(
      'Hi Jordan,\n\nthanks for the invite. Friday works.',
    );
  });
  it('splits only at real sentence boundaries', () => {
    const text =
      'Hi Jordan,\n\nPlease read https://example.com/a.b/c.html first. The ratio is 2.5 for now. ' +
      'Dr. Smith (e.g. the U.S. lead) agrees. He said "It works. Ship it." Then we left. We meet again soon. One more.';
    expect(body(text, 'Jordan <jordan@example.com>')).toBe(
      'Hi Jordan,\n\nPlease read https://example.com/a.b/c.html first. The ratio is 2.5 for now. ' +
        'Dr. Smith (e.g. the U.S. lead) agrees.\n\n' +
        'He said "It works. Ship it." Then we left.\n\nWe meet again soon. One more.',
    );
    expect(splitSentences('It costs $2.5 million. See www.example.com. Ok.')).toEqual([
      'It costs $2.5 million.',
      'See www.example.com.',
      'Ok.',
    ]);
  });
  it('keeps text that is already in paragraphs as it is', () => {
    const text = 'Hi Jordan,\n\nOne. Two. Three. Four. Five. Six.\n\nSeven.\n\nBest,\nSam Reed';
    expect(body(text, 'Jordan <jordan@example.com>', 'Sam Reed')).toBe(text);
  });
  it('adds a sign-off with the sender name to a substantial reply that has none', () => {
    expect(body('Hi Jordan,\n\nFriday works. I will bring the slides. Let me know if the room changes.', 'Jordan <jordan@example.com>', 'Sam Reed')).toBe(
      'Hi Jordan,\n\nFriday works. I will bring the slides. Let me know if the room changes.\n\nBest regards,\nSam Reed',
    );
  });
  it('leaves new, non-reply drafts without a greeting alone', () => {
    expect(body('Friday works for me.', undefined, undefined, false)).toBe('Friday works for me.');
  });
});

describe('recipient greeting', () => {
  it.each([
    ['Jordan Lavoie <jordan@example.com>', 'Jordan'],
    ['"Lavoie, Jordan" <jordan@example.com>', 'Jordan'],
    ['Acme <noreply@acme.example>', 'Acme team'],
    ['Newsdesk Team <news@newsdesk.example>', 'Newsdesk team'],
    ['Acme Support <help@acme.example>', 'Acme Support team'],
    ['person@example.org', ''],
    [undefined, ''],
  ])('%s -> %s', (recipient, expected) => {
    expect(recipientGreeting(recipient)).toBe(expected);
  });
});

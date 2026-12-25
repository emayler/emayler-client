import { atomWithStorage } from 'jotai/utils';
import { localAI, type Connection } from './local-ai';

export const actions = {
  reply: [
    'Draft reply',
    'Write a natural reply to the original email as a short plain-text message: a greeting line, then 2 to 4 short paragraphs with a blank line between them, then a closing phrase such as Best regards on its own line. Follow any notes in my draft. Reply in the language of the original email. If it is a newsletter, automated or marketing message, keep the reply brief and natural, not an essay. Do not write a name after the closing phrase and do not use placeholders.',
  ],
  brief: ['Short reply', 'Reply in one or two plain-text sentences after a greeting line, in the language of the original email. Follow any notes in my draft. Do not write a signature, a name or placeholders.'],
  write: ['Write', 'Write an email based on my notes: a greeting line, then short paragraphs with a blank line between them, then a closing phrase on its own line. Do not write a subject.'],
  polish: ['Polish', 'Polish only my draft. Preserve my tone and meaning.'],
  shorten: ['Shorten', 'Shorten only my draft. Keep the important details.'],
  subject: ['Subject', 'Write one short subject line for my draft. Return only that line.'],
  summarize: ['Summarize', 'Give up to three short bullets, one per line. Lead with the latest request or decision, then any deadline and next step. Use only stated facts. Omit subject, headings, repetition and greetings.'],
  tasks: [
    'Action items',
    'List decisions, outstanding tasks, owners and deadlines. Flag anything unclear.',
  ],
  suggest: ['Suggest reply', 'Draft a short plain-text reply to the latest email: a greeting line, one or two short paragraphs separated by a blank line, then a closing phrase such as Best regards on its own line. Reply in the language of the email. Do not write a name after the closing phrase and do not use placeholders.'],
  ask: ['Ask AI', ''],
} as const;
export type Action = keyof typeof actions;
export const threadActions: Action[] = ['summarize', 'tasks', 'suggest', 'ask'];
export const threadDefault = atomWithStorage<Action>('emayl.ai.thread', 'summarize');
export const replyActions: Action[] = ['reply', 'brief', 'ask'];
export const writingActions: Action[] = ['polish', 'shorten', 'write', 'ask'];
export const replyDefault = atomWithStorage<Action>('emayl.ai.reply', 'reply');
export const writingDefault = atomWithStorage<Action>('emayl.ai.writing', 'polish');
export function defaultAction(value: Action, choices: Action[]) {
  return choices.includes(value) ? value : choices[0];
}

export function connectAssistant(
  action: Action,
  included: string,
  connected: (provider: Connection | null) => void,
  run: (provider: Connection) => void,
  fail: (message: string) => void,
) {
  let active = true;
  void localAI<Connection | null>({ action: 'status' })
    .then((provider) => {
      if (!active) return;
      connected(provider);
      if (!provider || action === 'ask' || !threadActions.includes(action)) return;
      if (!included.trim()) {
        fail('There is no thread text available yet.');
        return;
      }
      run(provider);
    })
    .catch((error) => {
      if (active) fail(String(error));
    });
  return () => {
    active = false;
  };
}

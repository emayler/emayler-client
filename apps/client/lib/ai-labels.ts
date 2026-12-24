import { m } from '@/paraglide/messages';
import type { Action } from './ai-actions';
import type { Provider } from './local-ai';
import type { Feature } from './smart-mail';

/** Localized button labels. The prompts in `actions` stay English on purpose. */
export function actionLabel(action: Action): string {
  switch (action) {
    case 'reply':
      return m['pages.assistant.actionReply']();
    case 'brief':
      return m['pages.assistant.actionBrief']();
    case 'write':
      return m['pages.assistant.actionWrite']();
    case 'polish':
      return m['pages.assistant.actionPolish']();
    case 'shorten':
      return m['pages.assistant.actionShorten']();
    case 'subject':
      return m['pages.assistant.actionSubject']();
    case 'summarize':
      return m['pages.assistant.actionSummarize']();
    case 'tasks':
      return m['pages.assistant.actionTasks']();
    case 'suggest':
      return m['pages.assistant.actionSuggest']();
    case 'ask':
      return m['pages.assistant.actionAsk']();
  }
}

export function providerDetail(provider: Provider): string {
  switch (provider) {
    case 'apple':
      return m['pages.settings.ai.detailApple']();
    case 'chatgpt':
      return m['pages.settings.ai.detailChatgpt']();
    case 'go':
      return m['pages.settings.ai.detailGo']();
    case 'anthropic':
      return m['pages.settings.ai.detailAnthropic']();
    case 'openai':
      return m['pages.settings.ai.detailOpenai']();
    case 'gemini':
      return m['pages.settings.ai.detailGemini']();
    case 'zen':
      return m['pages.settings.ai.detailZen']();
    case 'openrouter':
      return m['pages.settings.ai.detailOpenrouter']();
  }
}

export function featureText(feature: Feature): [label: string, description: string] {
  switch (feature) {
    case 'briefing':
      return [m['pages.settings.smart.featBriefing'](), m['pages.settings.smart.featBriefingDesc']()];
    case 'inbox':
      return [m['pages.settings.smart.featInbox'](), m['pages.settings.smart.featInboxDesc']()];
    case 'follow':
      return [m['pages.settings.smart.featFollow'](), m['pages.settings.smart.featFollowDesc']()];
    case 'promises':
      return [m['pages.settings.smart.featPromises'](), m['pages.settings.smart.featPromisesDesc']()];
    case 'lists':
      return [m['pages.settings.smart.featLists'](), m['pages.settings.smart.featListsDesc']()];
    case 'style':
      return [m['pages.settings.smart.featStyle'](), m['pages.settings.smart.featStyleDesc']()];
    case 'proof':
      return [m['pages.settings.smart.featProof'](), m['pages.settings.smart.featProofDesc']()];
  }
}

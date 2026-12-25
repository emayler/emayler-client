import { localAI } from '@/lib/local-ai';
import { getListUnsubscribeAction } from '@/lib/email-utils';
import { trpcClient } from '@/providers/query-provider';
import type { ParsedMessage } from '@/types';

export const handleUnsubscribe = async ({
  emailData,
  account,
}: {
  emailData: ParsedMessage;
  account: string;
}): Promise<'done' | 'opened'> => {
  try {
    if (emailData.listUnsubscribe) {
      const listUnsubscribeAction = getListUnsubscribeAction({
        listUnsubscribe: emailData.listUnsubscribe,
        listUnsubscribePost: emailData.listUnsubscribePost,
      });
      if (listUnsubscribeAction) {
        switch (listUnsubscribeAction.type) {
          case 'get':
            // Opens in the browser, where the list asks what it needs to.
            window.open(listUnsubscribeAction.url, '_blank');
            return 'opened';
          case 'post':
            // The window may not reach other sites, so the app makes the request itself,
            // to the address in the stored message and never through a redirect.
            await localAI({
              action: 'unsubscribe',
              account,
              message: emailData.id,
              sender: emailData.sender.email,
              host: new URL(listUnsubscribeAction.url).hostname,
            });
            return 'done';
          case 'email':
            await trpcClient.mail.send.mutate({
              to: [
                {
                  email: listUnsubscribeAction.emailAddress,
                  name: listUnsubscribeAction.emailAddress,
                },
              ],
              subject: listUnsubscribeAction.subject.trim().length
                ? listUnsubscribeAction.subject
                : 'Unsubscribe Request',
              message: 'OpenMayl sent this email to unsubscribe from this mailing list.',
            });
            return 'done';
        }
      }
    }
    throw new Error('This message has no way to unsubscribe');
  } catch (error) {
    console.warn('Error unsubscribing');
    throw error;
  }
};

export const highlightText = (text: string, highlight: string) => {
  try {
    if (!highlight?.trim()) return text;

    const escapedHighlight = highlight.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
    const regex = new RegExp(`(${escapedHighlight})`, 'gi');

    if (!regex.test(text)) return text;
    regex.lastIndex = 0;

    const parts = text.split(regex);

    return parts.map((part, i) => {
      return i % 2 === 1 ? (
        <span
          key={part}
          className="ring-0.5 bg-primary/10 inline-flex items-center justify-center rounded px-1"
        >
          {part}
        </span>
      ) : (
        part
      );
    });
  } catch (error) {
    console.warn('Error highlighting text:', error);
    return text;
  }
};

import { redirect } from 'react-router';
import { authProxy } from '@/lib/auth-proxy';
import type { Route } from './+types/page';

export async function clientLoader({ request }: Route.ClientLoaderArgs) {
  const session = await authProxy.api.getSession({ headers: request.headers });
  if (!session) return redirect(`/login`);

  const url = new URL(request.url);
  const query = new URLSearchParams();
  for (const key of ['to', 'cc', 'bcc', 'subject', 'body', 'draftId']) {
    const value = url.searchParams.get(key);
    if (value) query.set(key, value);
  }
  return redirect(query.size ? `/mail/compose?${query}` : '/mail/inbox?isComposeOpen=true');
}

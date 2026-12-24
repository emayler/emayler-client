import { MailLayout } from '@/components/mail/mail';
import { authProxy } from '@/lib/auth-proxy';
import type { Route } from './+types/page';

export async function clientLoader({ request }: Route.ClientLoaderArgs) {
  const session = await authProxy.api.getSession({ headers: request.headers });
  if (!session) return Response.redirect(`/login`);
  return null;
}

export default function UnifiedInboxPage() {
  return <MailLayout unified />;
}

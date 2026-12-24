import { authProxy } from '@/lib/auth-proxy';
import type { Route } from './+types/page';
import { redirect } from 'react-router';

export async function clientLoader({ request }: Route.ClientLoaderArgs) {
  const session = await authProxy.api.getSession({ headers: request.headers });
  const folder = localStorage.getItem('emayl.startup');
  if (session?.user.id) throw redirect(folder === 'unified' || folder === 'draft' ? '/mail/' + folder : '/mail/inbox');
  throw redirect('/login');
}

export default function Home() {
  return null;
}

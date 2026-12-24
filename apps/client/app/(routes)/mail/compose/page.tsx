import { useOpenComposer } from '@/lib/compose-dock';
import { useEffect, useRef } from 'react';
import { authProxy } from '@/lib/auth-proxy';
import { escapeHtmlText } from '@/lib/sandboxed-email';
import { redirect, useLoaderData, useNavigate } from 'react-router';
import type { Route } from './+types/page';

export async function clientLoader({ request }: Route.ClientLoaderArgs) {
  const session = await authProxy.api.getSession({ headers: request.headers });
  if (!session) return redirect(`/login`);
  const url = new URL(request.url);
  const toParam = url.searchParams.get('to') ?? '';
  if (/^mailto:/i.test(toParam)) {
    // Client-side mailto parsing (no server round-trip): the registered
    // protocol handler lands here as /mail/compose?to=mailto:addr?subject=..
    let parsed: URL | null = null;
    try {
      parsed = new URL(toParam.replaceAll('+', '%2B'));
    } catch {
      parsed = null;
    }
    if (parsed) {
      // The pathname is still percent-encoded; searchParams values are already
      // decoded, so decoding them again would throw on a literal '%' (URIError).
      const decodePath = (v: string) => {
        try {
          return decodeURIComponent(v);
        } catch {
          return v;
        }
      };
      const query = parsed.searchParams;
      const param = (key: string) => query.get(key) ?? '';
      return {
        to: decodePath(parsed.pathname),
        subject: param('subject'),
        body: param('body'),
        cc: param('cc'),
        bcc: param('bcc'),
        draftId: undefined,
      };
    }
  }

  return Object.fromEntries(url.searchParams.entries()) as {
    to?: string;
    subject?: string;
    body?: string;
    draftId?: string;
    cc?: string;
    bcc?: string;
  };
}

export default function ComposePage() {
  const navigate = useNavigate();
  const params = useLoaderData<typeof clientLoader>();
  const openComposer = useOpenComposer();
  const opened = useRef(false);
  useEffect(() => {
    if (opened.current) return;
    opened.current = true;
    openComposer({
      initialTo: params.to,
      initialSubject: params.subject,
      initialBody: escapeHtmlText(params.body).replace(/\r?\n/g, '<br>'),
      initialCc: params.cc,
      initialBcc: params.bcc,
      draftId: params.draftId,
    });
    void navigate('/mail/inbox', { replace: true });
  }, [navigate, openComposer, params]);
  return null;
}

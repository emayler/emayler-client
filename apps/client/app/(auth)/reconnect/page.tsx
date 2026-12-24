import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert';
import { m } from '@/paraglide/messages';
import { ImapReconnectDialog } from '@/components/connection/imap-reconnect';
import { Stage, stageTitle } from '@/components/scene/stage';
import { Link, useSearchParams } from 'react-router';
import { Button } from '@/components/ui/button';

// Repurposed for the local client: reconnecting a connection is an IMAP
// reconnect (edit saved server settings / password), which already lives
// in components/connection/imap-reconnect.tsx.
export default function ReconnectPage() {
  const [params] = useSearchParams();
  const connectionId = params.get('connectionId');
  const email = params.get('email') || params.get('loginHint');

  return (
    <Stage>
      <h1 className={stageTitle}>{m['pages.auth.reconnect.title']()}</h1>
      <p className="text-muted-foreground mt-2 text-[15px]">
        {m['pages.auth.reconnect.description']()}
      </p>
      {email && <p className="mt-4 font-medium break-all">{email}</p>}
      <div className="mt-7 space-y-4">
        {connectionId ? (
          <>
            <ImapReconnectDialog connectionId={connectionId}>
              <Button className="h-12 w-full text-[15px] font-semibold">
                {m['pages.auth.reconnect.button']()}
              </Button>
            </ImapReconnectDialog>
            <p className="text-muted-foreground text-sm">
              {m['pages.auth.reconnect.hint']()}
            </p>
          </>
        ) : (
          <Alert className="bg-muted border-0">
            <AlertTitle>{m['pages.auth.reconnect.notSpecified']()}</AlertTitle>
            <AlertDescription>{m['pages.auth.reconnect.notSpecifiedBody']()}</AlertDescription>
          </Alert>
        )}
        <Link
          className="inline-flex min-h-11 items-center text-muted-foreground text-sm underline underline-offset-4"
          to="/settings/connections"
        >
          {m['pages.auth.reconnect.back']()}
        </Link>
      </div>
    </Stage>
  );
}

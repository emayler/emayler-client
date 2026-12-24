import { useQueryClient } from '@tanstack/react-query';
import { m } from '@/paraglide/messages';
import { useEmayler } from '@/components/connection/use-emayler';
import { Suspense, useState } from 'react';
import { ArrowLeft, Mail } from 'lucide-react';
import { useNavigate, useLocation } from 'react-router';
import { useQueryState } from 'nuqs';
import { Stage, stageTitle } from '@/components/scene/stage';
import { Button } from '@/components/ui/button';
import { requestAddConnection } from '@/lib/first-run';
import { ensureLocalProfile } from '@/lib/local-session';

function Login() {
  const queries = useQueryClient();
  const navigate = useNavigate();
  const { state } = useLocation();
  const [error] = useQueryState('error');
  const [failed, setFailed] = useState(false);
  async function other(paid = false) {
    try {
      await ensureLocalProfile(queries);
    } catch {
      setFailed(true);
      return;
    }
    if (!requestAddConnection(paid ? { presetId: 'emayler' } : {})) {
      setFailed(true);
      return;
    }
    navigate('/mail/inbox');
  }
  const { connect: emayler, waiting, problem, status } = useEmayler();
  return (
    <Stage
      back={
        state?.fromSettings && (
          <Button variant="ghost" disabled={waiting} onClick={() => navigate(-1)}>
            <ArrowLeft aria-hidden />
            {m['pages.auth.login.back']()}
          </Button>
        )
      }
    >
      <h1 className={stageTitle}>{m['pages.auth.login.title']()}</h1>
      <p className="text-muted-foreground mt-2 mb-8 text-[15px]">
        {m['pages.auth.login.subtitle']()}
      </p>
      {problem && (
        <div className="mb-5 text-[15px]">
          <p className="text-destructive font-medium" role="alert">
            {problem}
          </p>
          <button
            type="button"
            className="mt-2 font-medium underline underline-offset-4"
            onClick={() => void other(true)}
          >
            {m['pages.auth.login.usePassword']()}
          </button>
        </div>
      )}
      {waiting && (
        <p className="mb-5 text-[15px]" role="status">
          {status}
        </p>
      )}
      {(error || failed) && (
        <p role="alert" className="text-destructive mb-5 text-[15px] font-medium">
          {m['pages.auth.login.setupFailed']()}
        </p>
      )}
      <Choice
        primary
        title={m['pages.auth.login.emaylerTitle']()}
        detail={m['pages.auth.login.emaylerDetail']()}
        disabled={waiting}
        onClick={() => void emayler()}
      />
      <Choice
        title={m['pages.auth.login.otherTitle']()}
        detail={m['pages.auth.login.otherDetail']()}
        disabled={waiting}
        onClick={() => void other()}
      />
      <p className="text-muted-foreground mt-7 text-center text-sm">
        {m['pages.auth.login.newTo']()}{' '}
        <a
          href="https://emayler.com"
          target="_blank"
          rel="noreferrer"
          className="font-medium text-(--mail-accent) hover:underline"
        >
          {m['pages.auth.login.create']()}
        </a>
      </p>
    </Stage>
  );
}

function Choice({
  title,
  detail,
  primary,
  disabled,
  onClick,
}: {
  title: string;
  detail: string;
  primary?: boolean;
  disabled: boolean;
  onClick: () => void;
}) {
  return (
    <div className="mt-5">
      <Button
        variant={primary ? 'default' : 'secondary'}
        className="h-12 w-full text-[15px] font-semibold"
        disabled={disabled}
        onClick={onClick}
      >
        {!primary && <Mail aria-hidden strokeWidth={1.8} />}
        {title}
      </Button>
      <p className="text-muted-foreground mt-2 text-center text-sm">{detail}</p>
    </div>
  );
}

export function LoginClient() {
  return (
    <Suspense fallback={null}>
      <Login />
    </Suspense>
  );
}

import { createContext, useContext, useState, type ReactNode } from 'react';

const SwitchingContext = createContext<{
  isBusy: () => boolean;
  setLoading: (busy: boolean) => void;
} | null>(null);

export function LoadingProvider({ children }: { children: ReactNode }) {
  const [busy, setBusy] = useState(false);
  const [guard] = useState(() => {
    let pending = false;
    return {
      isBusy: () => pending,
      setLoading(value: boolean) {
        pending = value;
        setBusy(value);
      },
    };
  });

  return (
    <SwitchingContext.Provider value={guard}>
      {children}
      {/* Block clicks on the previous mailbox until account-scoped queries have reset. */}
      {busy && <div aria-hidden="true" className="fixed inset-0 z-loading" />}
    </SwitchingContext.Provider>
  );
}

export function useLoading() {
  const guard = useContext(SwitchingContext);
  if (!guard) throw new Error('useLoading must be used within a LoadingProvider');
  return guard;
}

import { lazy, Suspense } from 'react';

// Kept lazy so the root providers do not pull sonner (and its CSS) into the
// initial module graph; toast() calls before this mounts are queued by sonner
// and rendered as soon as the chunk resolves.
const LazyToaster = lazy(() => import('./sonner-toaster'));

const Toaster = () => (
  <Suspense fallback={null}>
    <LazyToaster />
  </Suspense>
);

export default Toaster;

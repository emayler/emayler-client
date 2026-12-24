import { Skeleton } from '../ui/skeleton';

/** Same geometry as an open message, so nothing moves when it arrives. */
export const MailDisplaySkeleton = () => (
  <div className="max-w-[720px]" aria-hidden>
    <Skeleton className="mt-1 h-5 w-52" />
    <div className="mt-9 mb-10 flex items-center gap-[15px]">
      <Skeleton className="size-[43px] rounded-full" />
      <div className="space-y-2">
        <Skeleton className="h-3.5 w-32" />
        <Skeleton className="h-3 w-20" />
      </div>
    </div>
    <div className="space-y-3">
      <Skeleton className="h-3.5 w-full" />
      <Skeleton className="h-3.5 w-[92%]" />
      <Skeleton className="h-3.5 w-3/5" />
    </div>
  </div>
);

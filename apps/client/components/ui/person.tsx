import { cn } from '@/lib/utils';

/** The drawn people from the web app: one sheet, six across, 29 in all. */
const PEOPLE = 29;

/** The same address always gets the same person, here and on the web. */
export function personFor(email: string): number {
  let hash = 0;
  for (const c of email.toLowerCase()) hash = (Math.imul(hash, 31) + c.charCodeAt(0)) >>> 0;
  return hash % PEOPLE;
}

/** Your own picture for an account: the photo it came with, or a drawn person. */
export function AccountPicture({
  email,
  picture,
  className,
}: {
  email: string;
  picture?: string | null;
  className?: string;
}) {
  if (picture)
    return (
      <img src={picture} alt="" className={cn('block size-8 shrink-0 rounded-full object-cover', className)} />
    );
  const face = personFor(email);
  return (
    <span
      aria-hidden="true"
      className={cn('block size-8 shrink-0 rounded-full bg-avatar', className)}
      style={{
        backgroundImage: "url('/img/people-v2.webp')",
        backgroundSize: '600% 500%',
        backgroundPosition: `${(face % 6) * 20}% ${Math.floor(face / 6) * 25}%`,
      }}
    />
  );
}

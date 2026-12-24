import { Avatar, AvatarFallback, AvatarImage } from './avatar';
import { memo, useState, useCallback, useMemo } from 'react';
import { useTRPC } from '@/providers/query-provider';
import { useQuery } from '@tanstack/react-query';
import { getEmailLogo } from '@/lib/utils';
import DOMPurify from 'dompurify';

export const getFirstLetterCharacter = (name?: string) => {
  if (!name) return '';
  // Two words, two initials; an address or a single name keeps its first letter.
  const words = name.includes('@') ? [name] : name.trim().split(/\s+/);
  return words
    .map((word) => word.match(/\p{L}/u)?.[0] ?? '')
    .filter(Boolean)
    .slice(0, 2)
    .join('')
    .toUpperCase();
};

interface BimiAvatarProps {
  email?: string;
  name?: string;
  className?: string;
  fallbackClassName?: string;
  onImageError?: (e: React.SyntheticEvent<HTMLImageElement>) => void;
}

export const BimiAvatar = memo(function BimiAvatar({
  email,
  name,
  className = 'h-8 w-8 rounded-full border dark:border-none',
  fallbackClassName = 'rounded-full bg-surface font-bold text-icon-subtle dark:bg-avatar',
  onImageError,
}: BimiAvatarProps) {
  const trpc = useTRPC();
  const [useDefaultFallback, setUseDefaultFallback] = useState(false);

  const { data: bimiData, isLoading } = useQuery({
    ...trpc.bimi.getByEmail.queryOptions({ email: email || '' }),
    enabled: !!email && !useDefaultFallback,
    staleTime: 1000 * 60 * 60 * 24, // Cache for 24 hours
    gcTime: 1000 * 60 * 60 * 24 * 7, // Keep in cache for 7 days
  });

  const fallbackImageSrc = useMemo(() => {
    if (useDefaultFallback || !email) return '';
    return getEmailLogo(email);
  }, [email, useDefaultFallback]);

  const handleFallbackImageError = useCallback(
    (e: React.SyntheticEvent<HTMLImageElement>) => {
      setUseDefaultFallback(true);
      if (onImageError) {
        onImageError(e);
      }
    },
    [onImageError],
  );

  const firstLetter = getFirstLetterCharacter(name || email);

  // Sanitizing is costly and this renders in every list row; only redo it when the logo changes.
  const sanitizedSvg = useMemo(
    () => (bimiData?.logo?.svgContent ? DOMPurify.sanitize(bimiData.logo.svgContent) : ''),
    [bimiData?.logo?.svgContent],
  );

  if (!email) {
    return (
      <Avatar className={className}>
        <AvatarFallback className={fallbackClassName}>{firstLetter}</AvatarFallback>
      </Avatar>
    );
  }

  return (
    <Avatar className={className}>
      {sanitizedSvg && !isLoading ? (
        <div
          className="flex h-full w-full items-center justify-center overflow-hidden rounded-full bg-white dark:bg-avatar"
          dangerouslySetInnerHTML={{ __html: sanitizedSvg }}
        />
      ) : fallbackImageSrc && !useDefaultFallback ? (
        <AvatarImage
          className="rounded-full bg-surface dark:bg-avatar"
          src={fallbackImageSrc}
          alt={name || email}
          onError={handleFallbackImageError}
        />
      ) : getEmailLogo(email) ? (
        <AvatarImage
          className="rounded-full bg-surface dark:bg-avatar"
          src={getEmailLogo(email)}
          alt={name || email}
          onError={handleFallbackImageError}
        />
      ) : (
        <AvatarFallback className={fallbackClassName}>{firstLetter}</AvatarFallback>
      )}
    </Avatar>
  );
});

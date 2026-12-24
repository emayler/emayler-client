import { useLocation, useNavigation, useParams } from 'react-router';
import { folderFromMailPathname } from '@/lib/mail-route';

/**
 * Folder for the current route, read synchronously from the pending
 * navigation (when the URL has already changed to the new folder) so list
 * queries key on the destination folder on the very first paint (M-03).
 */
export function useMailFolder() {
  const params = useParams<{ folder: string }>();
  const location = useLocation();
  const navigation = useNavigation();
  const pendingFolder =
    navigation.state !== 'idle'
      ? folderFromMailPathname(navigation.location?.pathname)
      : undefined;
  if (pendingFolder) return pendingFolder;
  return folderFromMailPathname(location.pathname) ?? params.folder;
}

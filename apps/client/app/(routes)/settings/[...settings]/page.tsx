import NotificationsPage from '../notifications/page';
import ConnectionsPage from '../connections/page';
import AppearancePage from '../appearance/page';
import ShortcutsPage from '../shortcuts/page';
import GeneralPage from '../general/page';
import { m } from '@/paraglide/messages';
import { useParams } from 'react-router';
import LabelsPage from '../labels/page';

const settingsPages: Record<string, React.ComponentType> = {
  general: GeneralPage,
  connections: ConnectionsPage,
  appearance: AppearancePage,
  shortcuts: ShortcutsPage,
  notifications: NotificationsPage,
  labels: LabelsPage,
};

export default function SettingsPage() {
  const params = useParams();
  // Splat route (`/settings/*`): the unmatched remainder lives in params['*'].
  const section = params['*']?.split('/')[0] || 'general';

  const SettingsComponent = settingsPages[section];

  if (!SettingsComponent) {
    return (
      <div className="text-muted-foreground p-6 text-sm">{m['pages.error.settingsNotFound']()}</div>
    );
  }

  return <SettingsComponent />;
}

import { Diagnostics } from '@/components/settings/mac-controls';
import { m } from '@/paraglide/messages';
import { AppUpdates } from '@/components/app-updates';
import { SettingsCard } from '@/components/settings/settings-card';
import { Link } from 'react-router';
export default function AboutPage() {
  return <SettingsCard title={m['navigation.settings.about']()} description={m['pages.settings.ui.aboutDescription']()}>
    <AppUpdates />
    <Diagnostics />
    <Link data-setting="welcome" className="inline-flex text-sm underline underline-offset-4" to="/login" state={{ fromSettings: true }}>{m['pages.settings.ui.welcome']()}</Link>
  </SettingsCard>;
}

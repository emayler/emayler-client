import { m } from '@/paraglide/messages';
import { InstantSetting } from '@/components/settings/instant-setting';
import { SettingsCard } from '@/components/settings/settings-card';
import { Link } from 'react-router';
export default function Reading() {
  return <SettingsCard title={m['navigation.settings.reading']()} description={m['pages.settings.ui.readingDescription']()}>
    <InstantSetting anchor="autoRead" name="autoRead" title={m['pages.settings.ui.autoReadTitle']()} description={m['pages.settings.ui.autoReadDescription']()} />
    <div className="flex flex-wrap gap-4 text-sm underline underline-offset-4"><Link to="/settings/privacy#externalImages">{m['pages.settings.ui.imagesLink']()}</Link><Link to="/settings/appearance">{m['pages.settings.ui.previewsLink']()}</Link></div>
  </SettingsCard>;
}

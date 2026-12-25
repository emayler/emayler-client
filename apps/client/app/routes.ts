import { type RouteConfig, index, layout, prefix, route } from '@react-router/dev/routes';

export default [
  index('page.tsx'),

  route('/login', '(auth)/login/page.tsx'),
  route('/login/reconnect', '(auth)/reconnect/page.tsx'),

  layout('(routes)/layout.tsx', [
    layout(
      '(routes)/mail/layout.tsx',
      prefix('/mail', [
        index('(routes)/mail/page.tsx'),
        route('/create', '(routes)/mail/create/page.tsx'),
        route('/compose', '(routes)/mail/compose/page.tsx'),
        route('/unified', '(routes)/mail/unified/page.tsx'),
        route('/:folder', '(routes)/mail/[folder]/page.tsx'),
      ]),
    ),
    route('/calendar', '(routes)/calendar/page.tsx'),
    route('/contacts', '(routes)/contacts/page.tsx'),
    route('/files', '(routes)/files/page.tsx'),
    layout(
      '(routes)/settings/layout.tsx',
      prefix('/settings', [
        index('(routes)/settings/page.tsx'),
        route('/ai', '(routes)/settings/ai/page.tsx'),
        route('/appearance', '(routes)/settings/appearance/page.tsx'),
        route('/connections', '(routes)/settings/connections/page.tsx'),
        route('/calendars', '(routes)/settings/calendars/page.tsx'),
        route('/rules', '(routes)/settings/rules/page.tsx'),
        route('/danger-zone', '(routes)/settings/danger-zone/page.tsx'),
        route('/reading', '(routes)/settings/reading/page.tsx'),
        route('/composing', '(routes)/settings/composing/page.tsx'),
        route('/about', '(routes)/settings/about/page.tsx'),
        route('/general', '(routes)/settings/general/page.tsx'),
        route('/labels', '(routes)/settings/labels/page.tsx'),
        // route('/categories', '(routes)/settings/categories/page.tsx'),
        route('/notifications', '(routes)/settings/notifications/page.tsx'),
        route('/privacy', '(routes)/settings/privacy/page.tsx'),
        route('/shortcuts', '(routes)/settings/shortcuts/page.tsx'),
        route('/*', '(routes)/settings/[...settings]/page.tsx'),
      ]),
    ),
    route('/*', 'meta-files/not-found.ts'),
  ]),
] satisfies RouteConfig;
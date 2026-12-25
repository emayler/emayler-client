import {
  AlarmClock,
  Archive,
  ArrowLeft,
  Bell,
  BookOpen,
  CalendarClock,
  CalendarDays,
  FilePenLine,
  Folder,
  Inbox,
  Info,
  Keyboard,
  ListFilter,
  Layers3,
  Palette,
  RotateCcw,
  Send,
  ShieldAlert,
  ShieldCheck,
  SlidersHorizontal,
  Sparkles,
  SquarePen,
  Star,
  Tag,
  Trash2,
  Users,
  UsersRound,
} from 'lucide-react';
import { m } from '@/paraglide/messages';

export interface NavItem {
  id?: string;
  title: string;
  url: string;
  icon: React.ComponentType<
    React.ComponentPropsWithRef<'svg'> & { size?: number; strokeWidth?: number }
  >;
  badge?: number;
  isBackButton?: boolean;
  isSettingsButton?: boolean;
  disabled?: boolean;
  target?: string;
  shortcut?: string;
  destructive?: boolean;
}

interface NavSection {
  title: string;
  items: NavItem[];
}

interface NavConfig {
  path: string;
  sections: NavSection[];
}

// ! items title has to be a message key (check messages/en.json)
export const navigationConfig: Record<string, NavConfig> = {
  mail: {
    path: '/mail',
    sections: [
      {
        title: 'Core',
        items: [
          {
            id: 'inbox',
            title: m['navigation.sidebar.inbox'](),
            url: '/mail/inbox',
            icon: Inbox,
            shortcut: 'g + i',
          },
          {
            id: 'unified',
            title: m['navigation.sidebar.unifiedInbox'](),
            url: '/mail/unified',
            icon: Layers3,
          },
          {
            id: 'starred',
            title: m['navigation.sidebar.starred'](),
            url: '/mail/starred',
            icon: Star,
            shortcut: 'g + r',
          },
          {
            id: 'snoozed',
            title: m['navigation.sidebar.snoozed'](),
            url: '/mail/snoozed',
            icon: AlarmClock,
            shortcut: 'g + z',
          },
          {
            id: 'drafts',
            title: m['navigation.sidebar.drafts'](),
            url: '/mail/draft',
            icon: FilePenLine,
            shortcut: 'g + d',
          },
          {
            id: 'sent',
            title: m['navigation.sidebar.sent'](),
            url: '/mail/sent',
            icon: Send,
            shortcut: 'g + t',
          },
          {
            id: 'scheduled',
            title: m['navigation.sidebar.scheduled'](),
            url: '/mail/scheduled',
            icon: CalendarClock,
            shortcut: 'g + h',
          },
        ],
      },
      {
        title: 'Management',
        items: [
          {
            id: 'archive',
            title: m['navigation.sidebar.archive'](),
            url: '/mail/archive',
            icon: Archive,
            shortcut: 'g + a',
          },
          {
            id: 'spam',
            title: m['navigation.sidebar.spam'](),
            url: '/mail/spam',
            icon: ShieldAlert,
          },
          {
            id: 'trash',
            title: m['navigation.sidebar.bin'](),
            url: '/mail/bin',
            icon: Trash2,
          },
        ],
      },
      {
        title: 'People',
        items: [
          {
            id: 'contacts',
            title: m['common.calendar.contacts'](),
            url: '/contacts',
            icon: UsersRound,
          },
        ],
      },
      {
        title: 'Planning',
        items: [
          {
            id: 'calendar',
            title: m['common.calendar.calendar'](),
            url: '/calendar',
            icon: CalendarDays,
          },
          {
            id: 'files',
            title: m['common.files.title'](),
            url: '/files',
            icon: Folder,
          },
        ],
      },
      // {
      //   title: "Categories",
      //   items: [
      //     {
      //       title: "Social",
      //       url: "/mail/inbox?category=social",
      //       icon: UsersIcon,
      //       badge: 972,
      //     },
      //     {
      //       title: "Updates",
      //       url: "/mail/inbox?category=updates",
      //       icon: BellIcon,
      //       badge: 342,
      //     },
      //     {
      //       title: "Forums",
      //       url: "/mail/inbox?category=forums",
      //       icon: MessageCircleIcon,
      //       badge: 128,
      //     },
      //     {
      //       title: "Shopping",
      //       url: "/mail/inbox?category=shopping",
      //       icon: CartIcon,
      //       badge: 8,
      //     },
      //   ],
      // },
    ],
  },
  settings: {
    path: '/settings',
    sections: [
      {
        title: 'Settings',
        items: [
          {
            title: m['common.actions.back'](),
            url: '/mail',
            icon: ArrowLeft,
            isBackButton: true,
          },

          {
            title: m['navigation.settings.general'](),
            url: '/settings/general',
            icon: SlidersHorizontal,
            shortcut: 'g + s',
          },
          {
            title: m['navigation.settings.connections'](),
            url: '/settings/connections',
            icon: Users,
          },
          {
            title: m['common.calendar.calendar'](),
            url: '/settings/calendars',
            icon: CalendarDays,
          },
          {
            title: m['pages.settings.rules.title'](),
            url: '/settings/rules',
            icon: ListFilter,
          },
          {
            title: m['navigation.settings.reading'](), url: '/settings/reading', icon: BookOpen,
          },
          {
            title: m['navigation.settings.composing'](), url: '/settings/composing', icon: SquarePen,
          },
          {
            title: m['navigation.settings.privacy'](),
            url: '/settings/privacy',
            icon: ShieldCheck,
          },
          {
            title: m['navigation.settings.appearance'](),
            url: '/settings/appearance',
            icon: Palette,
          },
          {
            title: 'AI',
            url: '/settings/ai',
            icon: Sparkles,
          },
          {
            title: m['navigation.settings.labels'](),
            url: '/settings/labels',
            icon: Tag,
          },
          //   {
          //     title: m['navigation.settings.categories'](),
          //     url: '/settings/categories',
          //     icon: Tabs,
          //   },
          {
            title: m['navigation.settings.shortcuts'](),
            url: '/settings/shortcuts',
            icon: Keyboard,
            shortcut: '?',
          },
          // {
          //   title: 'navigation.settings.signatures',
          //   url: '/settings/signatures',
          //   icon: MessageSquareIcon,
          //   disabled: true,
          // },
          // {
          //   title: 'navigation.settings.shortcuts',
          //   url: '/settings/shortcuts',
          //   icon: Tabs,
          //   disabled: true,
          // },
          {
            title: m['navigation.settings.about'](), url: '/settings/about', icon: Info,
          },
          {
            title: m['navigation.settings.alerts'](),
            url: '/settings/notifications',
            icon: Bell,
          },
        ].map((item) => ({
          ...item,
          isSettingsPage: true,
        })),
      },
      {
        title: m['navigation.settings.dangerZone'](),
        items: [
          {
            title: m['navigation.settings.deleteAccount'](),
            url: '/settings/danger-zone',
            icon: RotateCcw,
            destructive: true,
          },
        ].map((item) => ({
          ...item,
          isSettingsPage: true,
        })),
      },
    ],
  },
};

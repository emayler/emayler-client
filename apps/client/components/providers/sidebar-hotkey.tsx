import { useHotkeys } from 'react-hotkeys-hook';
import { useSidebar } from '@/components/ui/sidebar';

/** Cmd/Ctrl+B toggles the classic sidebar from anywhere in the app shell. */
export function SidebarHotkey() {
  const { toggleSidebar } = useSidebar();
  useHotkeys('meta+b, ctrl+b', (event) => {
    event.preventDefault();
    toggleSidebar();
  });
  return null;
}

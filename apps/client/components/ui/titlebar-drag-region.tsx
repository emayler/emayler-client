/**
 * Empty top-chrome zone that drags the window (and zoom-toggles on
 * double-click, via Tauri's built-in data-tauri-drag-region handling,
 * which routes a double-click to toggleMaximize — granted by
 * core:window:allow-toggle-maximize in capabilities/default.json).
 *
 * Use ONLY on dedicated, non-interactive elements (strips/spacers with
 * no children): buttons keep receiving clicks because this element is
 * their sibling, never their ancestor.
 */
export function TitlebarDragRegion({ className }: { className?: string }) {
  return <div data-tauri-drag-region="" aria-hidden="true" className={className} />;
}

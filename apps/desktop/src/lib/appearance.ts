import { onWindows } from './platform-word';

export type Appearance = 'system' | 'light' | 'dark';
const key = 'hb:desktop:appearance';
let nativeThemeUpdate = Promise.resolve();
// Linux: whether this session pushed an explicit theme to GTK. Until it does, GTK already
// follows the desktop (Tauri reads the color scheme at start), so System needs no push.
let linuxOverridden = false;
function onLinux(agent = typeof navigator === 'undefined' ? '' : navigator.userAgent) {
  return /Linux|X11/.test(agent) && !/Android|CrOS/.test(agent);
}
function prefersDark() {
  try { return typeof matchMedia === 'function' && matchMedia('(prefers-color-scheme: dark)').matches; }
  catch { return false; }
}
export function readAppearance(): Appearance {
  try { const value = localStorage.getItem(key); return value === 'light' || value === 'dark' ? value : 'system'; }
  catch { return 'system'; }
}
export function applyAppearance(value = readAppearance()) {
  if (value === 'system') delete document.documentElement.dataset.theme;
  else document.documentElement.dataset.theme = value;
  if (typeof window === 'undefined' || !('__TAURI_INTERNALS__' in window)) return;
  // Windows draws its caption separately from the page. Keep both in the chosen theme.
  if (onWindows()) {
    nativeThemeUpdate = nativeThemeUpdate.then(async () => {
      const { getCurrentWindow } = await import('@tauri-apps/api/window');
      await getCurrentWindow().setTheme(value === 'system' ? null : value);
    }).catch(() => { /* Keep the page usable if the native caption cannot be updated. */ });
  } else if (onLinux()) {
    // The GTK menu bar ignores the page's CSS. The window theme sets GTK's dark preference.
    // On GTK, setTheme(null) means light, so System is resolved to an explicit theme.
    if (value === 'system' && !linuxOverridden) return;
    linuxOverridden = true;
    nativeThemeUpdate = nativeThemeUpdate.then(async () => {
      const { getCurrentWindow } = await import('@tauri-apps/api/window');
      const win = getCurrentWindow();
      if (value !== 'system') { await win.setTheme(value); return; }
      // Clear our choice so the window reports the desktop's own color scheme, then pin it.
      await win.setTheme(null);
      const desktop = await win.theme().catch(() => null);
      await win.setTheme(desktop ?? (prefersDark() ? 'dark' : 'light'));
    }).catch(() => { /* Keep the page usable if the native menu bar cannot be updated. */ });
  }
}
export function saveAppearance(value: Appearance) {
  applyAppearance(value);
  try { localStorage.setItem(key, value); } catch { /* The current window can still use the selected appearance. */ }
}

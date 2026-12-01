import { useEffect, useState } from 'react';

/** 'dark' or 'light', following the app's data-theme and the system setting. Visuals redraw when it changes. */
export function currentTheme(): 'dark' | 'light' {
  if (typeof document === 'undefined') return 'dark';
  const set = document.documentElement.getAttribute('data-theme');
  if (set === 'dark' || set === 'light') return set;
  return typeof matchMedia === 'function' && matchMedia('(prefers-color-scheme: dark)').matches ? 'dark' : 'light';
}

export function useThemeKey(): 'dark' | 'light' {
  const [theme, setTheme] = useState(currentTheme);
  useEffect(() => {
    if (typeof document === 'undefined') return;
    const update = () => setTheme(currentTheme());
    const mo = typeof MutationObserver === 'function' ? new MutationObserver(update) : null;
    mo?.observe(document.documentElement, { attributes: true, attributeFilter: ['data-theme'] });
    const mq = typeof matchMedia === 'function' ? matchMedia('(prefers-color-scheme: dark)') : null;
    mq?.addEventListener?.('change', update);
    return () => { mo?.disconnect(); mq?.removeEventListener?.('change', update); };
  }, []);
  return theme;
}

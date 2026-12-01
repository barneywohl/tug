/** Desktop accessibility preferences (local webview storage only). */

export type TextScale = "default" | "large";
export type ReduceMotionPref = "system" | "on" | "off";
export type FocusRingPref = "default" | "strong";

export type A11yPrefs = {
  textScale: TextScale;
  reduceMotion: ReduceMotionPref;
  focusRing: FocusRingPref;
};

const STORAGE_KEY = "hb.desktop.a11y.v1";

export const DEFAULT_A11Y_PREFS: A11yPrefs = {
  textScale: "default",
  reduceMotion: "system",
  focusRing: "default",
};

export function readA11yPrefs(): A11yPrefs {
  if (typeof window === "undefined") return DEFAULT_A11Y_PREFS;
  try {
    const raw = window.localStorage.getItem(STORAGE_KEY);
    if (!raw) return DEFAULT_A11Y_PREFS;
    const parsed = JSON.parse(raw) as Partial<A11yPrefs>;
    return {
      textScale: parsed.textScale === "large" ? "large" : "default",
      reduceMotion: parsed.reduceMotion === "on" || parsed.reduceMotion === "off" ? parsed.reduceMotion : "system",
      focusRing: parsed.focusRing === "strong" ? "strong" : "default",
    };
  } catch {
    return DEFAULT_A11Y_PREFS;
  }
}

export function writeA11yPrefs(next: A11yPrefs): void {
  window.localStorage.setItem(STORAGE_KEY, JSON.stringify(next));
}

export function systemPrefersReducedMotion(): boolean {
  return typeof window !== "undefined" && window.matchMedia("(prefers-reduced-motion: reduce)").matches;
}

export function reducedMotionActive(prefs: A11yPrefs): boolean {
  if (prefs.reduceMotion === "on") return true;
  if (prefs.reduceMotion === "off") return false;
  return systemPrefersReducedMotion();
}

/** Apply prefs to the document root (idempotent). */
export function applyA11yPrefs(prefs: A11yPrefs, root: HTMLElement = document.documentElement): void {
  root.dataset.hbTextScale = prefs.textScale === "large" ? "large" : "";
  root.classList.toggle("hb-reduce-motion", reducedMotionActive(prefs));
  root.classList.toggle("hb-focus-strong", prefs.focusRing === "strong");
}

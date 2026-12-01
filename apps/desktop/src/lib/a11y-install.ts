import { applyA11yPrefs, readA11yPrefs, writeA11yPrefs, type A11yPrefs } from "./a11y-prefs";

let installed = false;

/** Wire storage + system media listeners once at startup. */
export function installA11yPrefs(): void {
  if (installed || typeof window === "undefined") return;
  installed = true;

  const sync = () => applyA11yPrefs(readA11yPrefs());
  sync();

  window.addEventListener("storage", (e) => {
    if (e.key === null || e.key.includes("hb.desktop.a11y")) sync();
  });
  window.addEventListener("hb:a11y-prefs", sync);

  const motion = window.matchMedia("(prefers-reduced-motion: reduce)");
  const onMotion = () => sync();
  motion.addEventListener?.("change", onMotion);
}

export function setA11yPrefs(next: A11yPrefs): void {
  writeA11yPrefs(next);
  applyA11yPrefs(next);
  window.dispatchEvent(new Event("hb:a11y-prefs"));
}

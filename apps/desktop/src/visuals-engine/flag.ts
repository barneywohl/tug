/**
 * The visuals engine flag. Off by default until review.
 *  - build: VITE_HB_TUG_VISUALS_ENGINE=1 turns it on for that build;
 *  - a person (or a walk) can override on this computer: localStorage "tug.visualsEngine" = "1" or "0".
 * When off, ```chart blocks draw with the 0.2.117 renderer and the prompt is unchanged.
 */
export function visualsEngineOn(): boolean {
  try {
    const local = typeof localStorage !== 'undefined' ? localStorage.getItem('tug.visualsEngine') : null;
    if (local === '1') return true;
    if (local === '0') return false;
  } catch { /* storage blocked: fall through to the build flag */ }
  try { return import.meta.env.VITE_HB_TUG_VISUALS_ENGINE === '1'; } catch { return false; }
}

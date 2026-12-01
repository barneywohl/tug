export const BROWSE_KEY = "hb:discover-browse";
/** Open home with the full model list showing (Ask's "Choose something else", Browse links). */
export function openFullList() { try { sessionStorage.setItem(BROWSE_KEY, "1"); } catch { /* ignore */ } }

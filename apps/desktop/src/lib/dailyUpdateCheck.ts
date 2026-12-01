/**
 * The daily automatic update check (L-W5-42 / G2-2 row 1: "Update checks —
 * once a day"). The privacy screen promises it, so it is wired, not implied.
 *
 * Who decides what:
 *  - WHEN the app may ask: only inside the app shell (`#/app/…`), i.e. after the
 *    user has left first run. Never on Welcome, never during the machine check
 *    (`/` and `/firstrun/check` render first run, not the shell), never on the
 *    one question, never on a review route. `autoCheckAllowed` is that rule.
 *  - WHETHER it is due: Rust (`update_auto_check`) — at most once per 24 h,
 *    against the persisted last-check time in prefs (`lastAutoCheckAt`, which a
 *    manual `Check for updates now` also resets), one in flight at a time. The
 *    UI asks once on entering the shell and then hourly; a not-due ask sends
 *    nothing.
 *  - WHAT is sent: the same single GET as the manual check, journaled as the
 *    update-check kind (its offline probe too) — so the egress journal and the
 *    P1-15 acceptance test see it like every other request.
 */
import { useEffect } from "react";
import { api } from "./bridge";

/** How often the shell asks Rust whether the daily check is due. */
export const AUTO_CHECK_POLL_MS = 60 * 60 * 1000;

/** True only for the app shell — first run is finished, no machine check running. */
export function autoCheckAllowed(route: string, libraryCorrupt = false): boolean {
  if (libraryCorrupt) return false;
  return route.startsWith("/app/");
}

type Timers = {
  setInterval: (fn: () => void, ms: number) => unknown;
  clearInterval: (id: unknown) => void;
};

const realTimers: Timers = {
  setInterval: (fn, ms) => window.setInterval(fn, ms),
  clearInterval: (id) => window.clearInterval(id as number),
};

/**
 * Ask once now, then every `pollMs`. Returns the stop function. A failure is
 * never thrown into the UI: an automatic check that could not reach the server
 * is recorded by Rust (prefs + journal) and simply tried again tomorrow.
 */
export function startDailyUpdateCheck(
  ask: () => Promise<unknown>,
  pollMs: number = AUTO_CHECK_POLL_MS,
  timers: Timers = realTimers,
): () => void {
  let stopped = false;
  const tick = () => {
    if (stopped) return;
    ask().catch(() => {});
  };
  tick();
  const id = timers.setInterval(tick, pollMs);
  return () => {
    stopped = true;
    timers.clearInterval(id);
  };
}

/** Mount once at the top of the app: runs only while `autoCheckAllowed`. */
export function useDailyUpdateCheck(allowed: boolean): void {
  useEffect(() => {
    if (!allowed) return;
    return startDailyUpdateCheck(() => api.updateAutoCheck());
  }, [allowed]);
}

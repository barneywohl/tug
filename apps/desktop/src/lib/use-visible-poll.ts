import { useEffect, useRef } from "react";

/** Poll only the visible page, with one read in flight and an immediate return refresh. */
export function useVisiblePoll(read: (current: () => boolean) => Promise<unknown>, milliseconds: number, enabled = true, identity?: unknown) {
  const latest = useRef(read); latest.current = read;
  useEffect(() => {
    if (!enabled) return;
    let active = true, running = false;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const current = () => active;
    const tick = async () => {
      if (!active || document.hidden || running) return;
      running = true;
      try { await latest.current(current); } catch { /* The owner displays read errors. */ }
      finally {
        running = false;
        if (active && !document.hidden) timer = setTimeout(() => void tick(), milliseconds);
      }
    };
    const visibility = () => { clearTimeout(timer); if (!document.hidden) void tick(); };
    document.addEventListener("visibilitychange", visibility);
    void tick();
    return () => { active = false; clearTimeout(timer); document.removeEventListener("visibilitychange", visibility); };
  }, [milliseconds, enabled, identity]);
}

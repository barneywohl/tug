/**
 * L-W5-42 "Update checks — once a day": the daily automatic check is wired,
 * and it can only run from inside the app shell (after first run, never during
 * the machine check). The 24 h rule itself is Rust's (`updates::auto_check_due`).
 */
import { describe, expect, it } from "vitest";
import { AUTO_CHECK_POLL_MS, autoCheckAllowed, startDailyUpdateCheck } from "./lib/dailyUpdateCheck";

describe("daily update check", () => {
  it("is allowed only inside the app shell", () => {
    for (const r of ["/app/discover", "/app/library", "/app/settings/updates", "/app/chat"]) expect(autoCheckAllowed(r)).toBe(true);
    // First run (Welcome, the machine check, the result, the one question) and review routes: never.
    for (const r of ["/", "/firstrun/check", "/firstrun/questions", "/w1/checking", "/dev", "/dev2", "/w2w5/x", "/dev/w3/x"]) {
      expect(autoCheckAllowed(r)).toBe(false);
    }
    // The corrupt-library rebuild owns the window: no check behind it.
    expect(autoCheckAllowed("/app/discover", true)).toBe(false);
  });

  it("asks once on entering the shell, then on every poll, and stops cleanly", async () => {
    let asks = 0;
    let tick: (() => void) | null = null;
    let cleared = false;
    const stop = startDailyUpdateCheck(
      () => {
        asks++;
        return Promise.resolve(null);
      },
      AUTO_CHECK_POLL_MS,
      {
        setInterval: (fn, ms) => {
          expect(ms).toBe(60 * 60 * 1000);
          tick = fn;
          return 1;
        },
        clearInterval: () => {
          cleared = true;
        },
      },
    );
    expect(asks).toBe(1);
    tick!();
    tick!();
    expect(asks).toBe(3);
    stop();
    expect(cleared).toBe(true);
    tick!();
    expect(asks).toBe(3);
  });

  it("never throws a failed check into the UI", async () => {
    const stop = startDailyUpdateCheck(() => Promise.reject(new Error("offline")), 1000, {
      setInterval: () => 1,
      clearInterval: () => {},
    });
    await new Promise((r) => setTimeout(r, 0));
    stop();
  });
});

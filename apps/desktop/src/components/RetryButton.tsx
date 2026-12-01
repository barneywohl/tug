import { useEffect, useRef, useState } from "react";
import "./retry.css";

/** Long enough to read "Checking…" even when the failure comes back at once. */
export const MIN_BUSY_MS = 700;

/**
 * Run `action` and keep the returned busy flag on for at least `minMs`, so an
 * instant failure still shows that a retry happened.
 */
export async function withMinimumBusy<T>(action: () => Promise<T> | T, minMs = MIN_BUSY_MS, wait = (ms: number) => new Promise<void>((r) => setTimeout(r, ms))): Promise<T> {
  const started = Date.now();
  try {
    return await action();
  } finally {
    const left = minMs - (Date.now() - started);
    if (left > 0) await wait(left);
  }
}

/**
 * Every "Try again" in the app: disabled while it runs, labelled
 * "Checking…" with a spinner, and always the same size and place so the
 * buttons around it do not move under the pointer.
 */
export function RetryButton({ onRetry, busy = false, label = "Try again", busyLabel = "Checking…", className = "btn", minMs = MIN_BUSY_MS }: {
  onRetry: () => Promise<unknown> | void;
  /** External in-flight state (e.g. a store's `loading`). */
  busy?: boolean;
  label?: string;
  busyLabel?: string;
  className?: string;
  minMs?: number;
}) {
  const [running, setRunning] = useState(false);
  const alive = useRef(true);
  useEffect(() => () => { alive.current = false; }, []);
  const active = busy || running;
  const click = async () => {
    if (active) return;
    setRunning(true);
    try { await withMinimumBusy(() => onRetry() ?? undefined, minMs); }
    catch { /* The caller shows the failure; the button only reports progress. */ }
    finally { if (alive.current) setRunning(false); }
  };
  return <button type="button" className={className} disabled={active} aria-busy={active || undefined} onClick={() => { void click(); }}>
    {active ? <><span className="retry-spinner" aria-hidden="true" />{busyLabel}</> : label}
  </button>;
}

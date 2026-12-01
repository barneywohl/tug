/** Earned-number formatting. Every figure here comes from a measured value. */

// [RULE] MB-UNIT-SITEWIDE (LOCK_CLEANUP 2026-09-27): every user-facing file /
// disk figure is DECIMAL — MB = bytes ÷ 1,000,000, GB = bytes ÷ 1,000,000,000,
// rounded — the same number macOS Finder shows for the file. One formatter,
// one number, everywhere (`formatBytes` in api.ts delegates here). Memory
// figures ("this Mac has 16 GB", "needs about 2 GB") are NOT file sizes and
// keep the binary GiB the OS reports for RAM (probe.rs / fit.rs).
const GB = 1_000_000_000;
const MB = 1_000_000;

/**
 * `4.2 GB` (one decimal under 100 GB, whole above — never `50.0`); under 1 GB
 * → whole MB (`491 MB`); a non-zero size never reads `0 MB`.
 */
export function fmtGb(bytes: number): string {
  if (bytes >= GB) {
    const gb = bytes / GB;
    const v = gb >= 100 ? Math.round(gb) : Math.round(gb * 10) / 10;
    return Number.isInteger(v) ? `${v} GB` : `${v.toFixed(1)} GB`;
  }
  const mb = Math.round(bytes / MB);
  return `${bytes > 0 ? Math.max(1, mb) : 0} MB`;
}

/** Memory: "about N GB" a program needs (mirrors fit.rs `about_gb`, GiB). */
export function aboutGb(bytes: number): number {
  return Math.max(1, Math.round(bytes / (1024 * 1024 * 1024)));
}

/** `3 min` / `40 sec` / `1 hr 10 min` for an earned ETA (seconds). */
export function fmtEta(seconds: number): string {
  if (seconds < 60) return `${Math.max(1, Math.round(seconds))} sec`;
  const m = Math.round(seconds / 60);
  if (m < 60) return `${m} min`;
  const h = Math.floor(m / 60);
  const rm = m % 60;
  return rm ? `${h} hr ${rm} min` : `${h} hr`;
}

/** Relative time for `Last checked {time}` (L-W5-4). */
export function relTime(iso: string, now: number = Date.now()): string {
  const t = Date.parse(iso);
  if (Number.isNaN(t)) return iso;
  const s = Math.max(0, Math.round((now - t) / 1000));
  if (s < 60) return "just now";
  const m = Math.round(s / 60);
  if (m < 60) return m === 1 ? "1 minute ago" : `${m} minutes ago`;
  const h = Math.round(m / 60);
  if (h < 24) return h === 1 ? "1 hour ago" : `${h} hours ago`;
  const d = Math.round(h / 24);
  if (d === 1) return "yesterday";
  return `${d} days ago`;
}

/** `Sep 24` for the [DRAFT] stale-cache line. */
export function shortDate(iso: string): string {
  const t = new Date(iso);
  if (Number.isNaN(t.getTime())) return iso;
  return t.toLocaleDateString("en-US", { month: "short", day: "numeric" });
}

/** `09:41:02` / `Yesterday` / `2 days ago` for receipt rows. */
export function receiptTime(iso: string, now: number = Date.now()): string {
  const t = new Date(iso);
  if (Number.isNaN(t.getTime())) return iso;
  const dayMs = 86_400_000;
  const days = Math.floor((now - t.getTime()) / dayMs);
  if (days <= 0) return t.toLocaleTimeString("en-GB", { hour12: false });
  if (days === 1) return "Yesterday";
  return `${days} days ago`;
}

/**
 * W3-J1 journal row date: `{relative date}, {time}` — `Today` / `Yesterday` /
 * `{Mon} {d}` by the viewer's calendar day, time as `9:41 AM`.
 */
export function journalStamp(iso: string, now: Date = new Date()): string {
  const t = new Date(iso);
  if (Number.isNaN(t.getTime())) return iso;
  const day = (d: Date) => new Date(d.getFullYear(), d.getMonth(), d.getDate()).getTime();
  const diff = Math.round((day(now) - day(t)) / 86_400_000);
  const date = diff === 0 ? "Today" : diff === 1 ? "Yesterday" : t.toLocaleDateString("en-US", { month: "short", day: "numeric" });
  const time = t.toLocaleTimeString("en-US", { hour: "numeric", minute: "2-digit" });
  return `${date}, ${time}`;
}

/** Local 24-hour time of this list, independent of the system clock format. */
export function listTime(iso: string): string {
  const d = new Date(iso);
  return `${String(d.getHours()).padStart(2, "0")}:${String(d.getMinutes()).padStart(2, "0")}`;
}

import { useEffect, useMemo, useSyncExternalStore } from "react";
import { api, validCachedProgram, type Program } from "./bridge";
import { catalogNextCursor, catalogQueryIdentity } from "../../shared-catalog/lib/run-anything-catalog.mjs";

type Mode = "ready" | "all";
type SavedPage = { rows: Program[]; total: number; savedAt: string; nextCursor: string | null };
export const DISCOVER_CACHE_KEY = "hb.desktop.discover.v1";
export const DISCOVER_TIMEOUT_MS = 25_000;
const MAX_RETRIES = 3;
const empty = { query: "", mode: "ready" as Mode, cursor: 0, pages: [] as Program[], total: 0,
  nextCursor: null as string | null, loading: false, error: null as string | null,
  offline: false, degraded: false, stale: false, partial: false, savedAt: null as string | null,
  retryAt: null as number | null, retryScheduled: false, retryBlocked: false };

function readCache(): Record<string, SavedPage> {
  try {
    const raw = window.localStorage.getItem(DISCOVER_CACHE_KEY);
    if (!raw || raw.length > 2_000_000) return {};
    const entries = Object.entries(JSON.parse(raw));
    if (entries.length > 20) return {};
    return Object.fromEntries(entries.filter((entry): entry is [string, SavedPage] => {
      const p = entry[1] as SavedPage | null;
      const cursor = Number(entry[0].split("\0").pop());
      return !!p && Array.isArray(p.rows) && p.rows.length > 0 && p.rows.length <= 48
        && p.rows.every(validCachedProgram) && Number.isSafeInteger(p.total) && p.total >= 0
        && typeof p.savedAt === "string" && Number.isFinite(Date.parse(p.savedAt))
        && (p.nextCursor === null || (typeof p.nextCursor === "string" && /^\d+$/.test(p.nextCursor) && Number.isSafeInteger(Number(p.nextCursor)) && Number(p.nextCursor) > cursor));
    }));
  } catch { return {}; }
}

/** Metadata only. Saved rows navigate to a fresh detail check; they never authorize downloads. */
export class DiscoverCatalog {
  private state = { ...empty };
  private listeners = new Set<() => void>();
  private generation = 0;
  private timer: ReturnType<typeof setTimeout> | undefined;
  private cancelRequest: (() => void) | undefined;
  private cache = readCache();
  private provenance = new Map<string, { savedAt: string | null; uncertain: boolean }>();
  private listStatus(rows: Program[]) {
    const stamps = rows.map(p => this.provenance.get(p.id)?.savedAt).filter((stamp): stamp is string => !!stamp).sort();
    return { savedAt: stamps[0] ?? null, degraded: rows.some(p => this.provenance.get(p.id)?.uncertain) };
  }
  constructor(private fetchPage = api.catalogPage, private readSaved = api.catalogCached) {}
  getSnapshot = () => this.state;
  subscribe = (fn: () => void) => { this.listeners.add(fn); return () => { this.listeners.delete(fn); }; };
  private publish(patch: Partial<typeof empty>) { this.state = { ...this.state, ...patch }; this.listeners.forEach(fn => fn()); }
  cancel = () => {
    ++this.generation;
    clearTimeout(this.timer); this.timer = undefined;
    this.cancelRequest?.(); this.cancelRequest = undefined;
    this.publish({ loading: false, retryAt: null, retryScheduled: false, retryBlocked: false });
  };
  run = async (query: string, mode: Mode, cursor = 0, attempt = 0): Promise<void> => {
    // An explicit retry also respects the server's minimum wait.
    if (!attempt && query === this.state.query && mode === this.state.mode && this.state.retryBlocked && this.state.retryAt && Date.now() < this.state.retryAt) return;
    this.cancel();
    const gen = this.generation;
    const key = catalogQueryIdentity({ query, mode, cursor });
    const saved = this.cache[key];
    const same = query === this.state.query && mode === this.state.mode;
    const before = same ? this.state.pages : [];
    if (!same) this.provenance.clear();
    const visible = cursor ? [...new Map([...before, ...(saved?.rows ?? [])].map(p => [p.id, p])).values()] : saved?.rows ?? before;
    for (const p of saved?.rows ?? []) this.provenance.set(p.id, { savedAt: saved!.savedAt, uncertain: true });
    this.publish({ query, mode, cursor, loading: true, error: null,
      pages: visible, total: saved?.total ?? (same ? this.state.total : 0),
      nextCursor: cursor ? this.state.nextCursor : saved?.nextCursor ?? null,
      ...this.listStatus(visible), stale: !!visible.length && same && this.state.stale,
      partial: !!visible.length && same && this.state.partial, offline: false });
    let liveResult = false;
    // Read existing native metadata alongside the refresh. It only supplies
    // navigation while this exact initial request has no usable live result.
    if (query === "" && mode === "ready" && cursor === 0 && !visible.length) {
      void Promise.resolve().then(() => this.readSaved()).then(saved => {
        if (gen !== this.generation || liveResult || this.state.pages.length || !saved
          || saved.query || !Array.isArray(saved.programs) || !saved.programs.length || saved.programs.length > 48
          || !saved.programs.every(validCachedProgram) || !Number.isSafeInteger(saved.total) || saved.total < 0
          || typeof saved.fetchedAt !== "string" || !Number.isFinite(Date.parse(saved.fetchedAt))) return;
        const rows = saved.programs.map(p => ({ ...p, readiness: "unknown" as const, downloadReadyHint: false,
          sampleFiles: p.sampleFiles?.map(file => ({ ...file, downloadUrl: null })) }));
        for (const p of rows) this.provenance.set(p.id, { savedAt: saved.fetchedAt, uncertain: true });
        this.publish({ pages: rows, total: saved.total, nextCursor: null,
          savedAt: saved.fetchedAt, degraded: true, stale: this.state.stale || !!saved.stale,
          partial: this.state.partial || !!saved.partial });
      }).catch(() => { /* A missing/unreadable saved list never delays the real request. */ });
    }
    let retryAfter = 0;
    let uncertain = false;
    let timeout: ReturnType<typeof setTimeout> | undefined;
    try {
      const envelope = await Promise.race([
        this.fetchPage(query, mode, cursor),
        new Promise<never>((_, reject) => {
          this.cancelRequest = () => reject(new Error("catalog_request_superseded"));
          timeout = setTimeout(() => reject(new Error("timeout")), DISCOVER_TIMEOUT_MS);
        }),
      ]);
      if (gen !== this.generation) return;
      if (!Array.isArray(envelope.rows)) throw new Error("invalid_catalog_response");
      const rows = (envelope.rows as unknown[]).filter(validCachedProgram);
      if (rows.length !== envelope.rows.length) throw new Error("invalid_catalog_response");
      retryAfter = typeof envelope.retryAfterSeconds === "number" && Number.isFinite(envelope.retryAfterSeconds) ? Math.max(0, envelope.retryAfterSeconds) : 0;
      uncertain = !!(envelope.partial || envelope.degraded || envelope.stale || envelope.savedAt || envelope.retryable)
        || rows.some(p => p.stale || p.degraded || p.partial);
      liveResult = rows.length > 0 || !uncertain;
      const pages = cursor ? [...new Map([...before, ...rows].map(p => [p.id, p])).values()] : rows;
      const total = Number.isSafeInteger(envelope.total) && Number(envelope.total) >= 0 ? Number(envelope.total) : pages.length;
      const nextCursor = catalogNextCursor(envelope, rows.length, cursor);
      const stamp = typeof envelope.savedAt === "string" && Number.isFinite(Date.parse(envelope.savedAt)) ? envelope.savedAt : null;
      if (!uncertain && rows.length) {
        this.cache[key] = { rows, total, nextCursor, savedAt: new Date().toISOString() };
        const keys = Object.keys(this.cache);
        keys.slice(0, Math.max(0, keys.length - 20)).forEach(k => { delete this.cache[k]; });
        try { const json = JSON.stringify(this.cache); if (json.length <= 2_000_000) window.localStorage.setItem(DISCOVER_CACHE_KEY, json); } catch { /* Storage failure must not hide a usable live list. */ }
      }
      const keep = uncertain && !rows.length;
      if (!keep) {
        if (!cursor) this.provenance.clear();
        for (const p of rows) this.provenance.set(p.id, { savedAt: stamp, uncertain });
      }
      const listStatus = this.listStatus(keep ? this.state.pages : pages);
      this.publish({ pages: keep ? this.state.pages : pages, total: keep ? this.state.total : total,
        nextCursor: keep ? null : nextCursor, savedAt: listStatus.savedAt,
        degraded: uncertain || listStatus.degraded, stale: !!envelope.stale || (keep && this.state.stale),
        partial: !!envelope.partial || (keep && this.state.partial),
        error: keep ? "catalog_unavailable" : null });
    } catch (error) {
      if (gen !== this.generation) return;
      const text = String(error);
      const delay = /retryAfterSeconds[=:](\d+(?:\.\d+)?(?:e[+-]?\d+)?)(?=$|[\s;)])/i.exec(text);
      retryAfter = delay ? Number(delay[1]) : 0;
      uncertain = true;
      this.publish({ error: text, offline: !navigator.onLine, degraded: true, nextCursor: null,
        savedAt: this.state.savedAt ?? saved?.savedAt ?? null });
    } finally {
      clearTimeout(timeout);
      if (gen === this.generation) { this.cancelRequest = undefined; this.publish({ loading: false }); }
    }
    if (gen !== this.generation || !uncertain) return;
    // Browsing unknown rows alone is useful; only failed/stale/partial reads retry.
    const delayMs = Math.max(Math.min(60, 5 * 2 ** attempt), retryAfter) * 1000;
    const canSchedule = Number.isFinite(delayMs) && delayMs <= 2_147_483_647;
    this.publish({ retryAt: Date.now() + delayMs, retryScheduled: canSchedule && attempt < MAX_RETRIES, retryBlocked: retryAfter > 0 });
    // Keep the server's not-before floor even when a JS timer cannot represent it.
    if (!canSchedule) return;
    this.timer = setTimeout(() => {
      this.timer = undefined;
      this.publish({ retryAt: null, retryScheduled: false, retryBlocked: false });
      if (attempt < MAX_RETRIES) void this.run(query, mode, cursor, attempt + 1);
    }, delayMs);
  };
}

export function useDiscoverCatalog(fetchPage = api.catalogPage) {
  const catalog = useMemo(() => new DiscoverCatalog(fetchPage), [fetchPage]);
  useEffect(() => () => catalog.cancel(), [catalog]);
  const state = useSyncExternalStore(catalog.subscribe, catalog.getSnapshot, catalog.getSnapshot);
  return { state, run: catalog.run, cancel: catalog.cancel };
}

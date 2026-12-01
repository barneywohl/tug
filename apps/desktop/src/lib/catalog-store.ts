import { W2 } from "./locks-w2w5";
import { listTime } from "./format";
import { useSyncExternalStore } from "react";
import { api, readinessOf, sortByReadiness, type CatalogView, type MachineMemory, type Program, type ServeCheck } from "./bridge";

export type CatalogState = {
  rows: Record<string, Program>;
  view: CatalogView | null;
  loading: boolean;
  machine: MachineMemory | null;
  announcement: string;
};

export function readinessAnnouncement(before: Record<string, Program>, after: Program[]): string {
  const counts = {ready: 0, unknown: 0, blocked: 0};
  for (const p of after) if (before[p.id] && readinessOf(before[p.id]) !== readinessOf(p)) ++counts[readinessOf(p)];
  return (["ready", "unknown", "blocked"] as const).filter((state) => counts[state]).map((state) => W2.READINESS_CHANGED(counts[state], state === "ready" ? "Ready" : state === "unknown" ? "Checking" : "Not available")).join(" ");
}

/** List and detail resolve ids through this one store, including plan answers. */
export class CatalogStore {
  private state: CatalogState = { rows: {}, view: null, loading: false, machine: null, announcement: "" };
  private listeners = new Set<() => void>();
  private generation = 0;
  private rechecks = 0;
  private timer: ReturnType<typeof setTimeout> | undefined;
  private started = false;
  private savedViews = new Map<string, CatalogView>();
  private detailRequests = new Map<string, Promise<ServeCheck>>();
  constructor(private bridge = api) {}
  getSnapshot = () => this.state;
  subscribe = (listener: () => void) => {
    this.listeners.add(listener);
    return () => { this.listeners.delete(listener); };
  };
  private publish(patch: Partial<CatalogState>) {
    this.state = { ...this.state, ...patch };
    this.listeners.forEach((listener) => listener());
  }
  private accept(view: CatalogView) {
    const rows = { ...this.state.rows };
    for (const p of view.catalog?.programs ?? []) rows[p.id] = p;
    const resolved = this.resolve(view, rows);
    if (resolved.catalog && !resolved.error) this.savedViews.set(resolved.catalog.query ?? "", resolved);
    const announcement = resolved.error ? resolved.catalog ? W2.REFRESH_FAILED(listTime(resolved.catalog.fetchedAt)) : W2.LIST_LOAD_FAILED
      : readinessAnnouncement(this.state.rows, resolved.catalog?.programs ?? []) || W2.LIST_LOADED(resolved.catalog?.programs.length ?? 0);
    this.publish({ rows, view: resolved, announcement });
  }
  private resolve(view: CatalogView, rows: Record<string, Program>): CatalogView {
    return view.catalog ? { ...view, catalog: { ...view.catalog, programs: sortByReadiness(view.catalog.programs.map((p) => rows[p.id])) } } : view;
  }
  ensureLoaded = async () => {
    if (this.started) return;
    this.started = true;
    void this.bridge.machineMemory().then((machine) => this.publish({ machine })).catch(() => {});
    this.publish({ loading: true, announcement: this.state.view?.catalog ? W2.UPDATING_LIST : W2.LOADING });
    try {
      const cached = await this.bridge.catalogCached();
      if (cached && !this.state.view) this.accept({ catalog: cached, source: "cached", stale: !!cached.stale, offline: false, error: null });
    } catch { /* A missing cache leaves the first-load state. */ }
    await this.load(null, true);
  };
  load = async (query: string | null, force = true) => {
    const generation = ++this.generation;
    clearTimeout(this.timer);
    this.timer = undefined;
    this.rechecks = 0;
    const saved = this.savedViews.get(query ?? "");
    if (saved) this.publish({ view: this.resolve(saved, this.state.rows) });
    await this.request(query, force, generation, 0);
  };
  private async request(query: string | null, force: boolean, generation: number, rechecks: number) {
    this.publish({ loading: true, announcement: this.state.view?.catalog ? W2.UPDATING_LIST : W2.LOADING });
    let view: CatalogView;
    try {
      view = await this.bridge.catalogLoad(query, force);
    } catch (e) {
      view = { catalog: null, source: "none", stale: false, offline: false, error: String(e) };
    }
    if (generation !== this.generation) return;
    // A failed refresh keeps the query and timestamp of the list already on screen.
    if (view.error && this.state.view?.catalog) {
      view = { ...view, catalog: this.state.view.catalog, source: this.state.view.source, stale: true };
    }
    this.accept(view);
    this.publish({ loading: false });
    this.rechecks = rechecks;
    this.scheduleRecheck();
  }
  private scheduleRecheck() {
    const view = this.state.view;
    if (this.state.loading || this.timer || view?.error || !view?.catalog?.programs.some((p) => readinessOf(p) === "unknown") || this.rechecks >= 2) return;
    const seconds = Math.max(1, view.catalog.retryAfterSeconds ?? 10);
    const generation = this.generation;
    const next = this.rechecks + 1;
    this.timer = setTimeout(() => {
      this.timer = undefined;
      void this.request(view.catalog!.query ?? null, true, generation, next);
    }, seconds * 1000);
  }

  rememberProgram = (program: Program) => { this.publish({ rows: { ...this.state.rows, [program.id]: program } }); };

  /** Resolve exact off-page identities through a fresh plan, without replacing the shelf. */
  resolveProgram = (id: string): Promise<ServeCheck> => {
    const pending = this.detailRequests.get(id);
    if (pending) return pending;
    const request = this.bridge.serveCheck(id, () => {}).then(check => {
      if (check.artifactId !== id || !check.program || check.program.id !== id) throw new Error("model_detail_identity_changed");
      this.rememberProgram(check.program);
      this.applyPlan(id, check);
      return check;
    }).finally(() => { if (this.detailRequests.get(id) === request) this.detailRequests.delete(id); });
    this.detailRequests.set(id, request);
    return request;
  };

  applyPlan = (id: string, check: ServeCheck) => {
    const p = this.state.rows[id];
    if (!p) return;
    const file = check.defaultFile;
    const rows = { ...this.state.rows, [id]: {
      ...p, readiness: check.state, downloadReadyHint: check.state === "ready", sampleFiles: check.files,
      ...(file ? { fileName: file.path, fileSizeBytes: file.sizeBytes || null, fit: file.fit ?? p.fit } : {}),
    } };
    this.publish({ rows, view: this.state.view ? this.resolve(this.state.view, rows) : null, announcement: readinessAnnouncement(this.state.rows, [rows[id]]) || this.state.announcement });
    this.scheduleRecheck();
  };
  dispose() { clearTimeout(this.timer); ++this.generation; }
}

export const catalogStore = new CatalogStore();
export function useCatalogStore() {
  return useSyncExternalStore(catalogStore.subscribe, catalogStore.getSnapshot, catalogStore.getSnapshot);
}

import { licenseFromMetadata } from "./labels";
/**
 * Typed bridge to the W2/W5 Rust commands (commands.rs), with an HONEST
 * plain-browser fallback for review/screenshots:
 *   - the catalog + NV-5 serve check hit the REAL API through the Vite proxy;
 *   - anything that needs the native core (disk, downloads, prefs, move,
 *     journal) reports `null`/throws `NOT_IN_APP` — it never fakes a value.
 */
import { isTauri } from "./tauri";
import { projectArtifactAccess, type ArtifactAccess } from "./model-access";
import { fixtureFit, type Fit } from "./fit";
import { catalogSearchPath } from "../../shared-catalog/lib/run-anything-catalog.mjs";
import { resolveRepoSearchUrl } from "../../shared-catalog/lib/catalog-search-input.mjs";

// ------------------------------------------------------------------ types

export type ProgramFile = {
  path: string;
  sizeBytes: number;
  /** The ONE fit (`fit.rs`), attached by the core at call time. */
  fit?: Fit | null;
  sha256: string | null;
  format: string;
  downloadUrl: string | null;
  /** LABEL only: the server marks this file scan-flagged. */
  scanFlagged?: boolean;
};

export type Readiness = "ready" | "unknown" | "blocked";

export type Program = {
  id: string;
  name: string;
  owner: string;
  repo: string;
  task: string;
  purpose: string;
  license: string;
  /** LABEL only (Rust labels.rs): "License: {x}" / "License: unknown" / "No license listed". */
  licenseLabel?: string;
  /** LABEL only: some file of this program is scan-flagged. */
  scanFlagged?: boolean;
  sizeBytes: number | null;
  downloadReadyHint: boolean;
  /** Optional only for pre-release caches and old review fixtures. */
  readiness?: Readiness;
  stale?: boolean;
  partial?: boolean;
  degraded?: boolean;
  /** W4-D1-5D: this program's bytes are on our storage (per row, from the catalog's hosting block). */
  bytesOnStorage?: boolean;
  /** BHD-DESK-LW-1: epoch this install first saw the program (local first-seen store); absent = unknown. */
  firstSeenEpoch?: number | null;
  tags: string[];
  fileSizeBytes: number | null;
  fileName: string | null;
  sampleFiles?: ProgramFile[];
  /** The ONE fit (`fit.rs`) for the default file, attached by the core. */
  fit?: Fit | null;
};

export type Catalog = {
  fetchedAt: string;
  fetchedAtEpoch: number;
  total: number;
  programs: Program[];
  query?: string | null;
  partial?: boolean;
  degraded?: boolean;
  stale?: boolean;
  retryAfterSeconds?: number | null;
};

export type CatalogView = {
  catalog: Catalog | null;
  source: "fresh" | "cached" | "none";
  stale: boolean;
  offline: boolean;
  error: string | null;
};

export type ServeCheck = {
  program?: Program | null;
  /** Full server download-plan (includes chatContract); not a ProgramFile projection. */
  sourcePlan?: Record<string, unknown> | null;
  artifactId: string;
  state: Readiness;
  downloadReady: boolean;
  reasonCodes: string[];
  byteVerificationStatus: string;
  files: ProgramFile[];
  defaultFile: ProgramFile | null;
  evaluatedAt: string;
  /** LABEL only: the licence label of the plan's artifact. */
  licenseLabel?: string | null;
};

export type Preflight = {
  freeBytes: number;
  totalBytes: number;
  ok: boolean;
  plenty: boolean;
  locationName: string;
};

export type DlState =
  | "queued" | "connecting" | "getting" | "stalled" | "paused" | "offline" | "diskFull"
  | "cancelled" | "failed" | "interrupted" | "partialVanished" | "hashResume"
  | "checking" | "ready" | "mismatch" | "checkFailed"
  // W4: an L9 import (no rail) and its honest no-fingerprint outcome.
  | "unwatched" | "checkUnavailable";

export type CheckResult = {
  verdict: "matched" | "mismatched" | "failed";
  actualSha256: string | null;
  expectedSha256: string | null;
  bytesHashed: number;
  checkedAt: string;
};

export type Job = {
  id: string;
  programId: string;
  name: string;
  fileName: string;
  url: string;
  expectedSha256: string | null;
  state: DlState;
  bytesDone: number;
  bytesTotal: number | null;
  speedBps: number;
  etaSeconds: number | null;
  etaWithheld: boolean;
  resumable: boolean;
  bytesVerifiedOnDisk: boolean;
  strikes: number;
  resumedAtPct: number | null;
  queuedBehind: string | null;
  failReason: string | null;
  checkProgress: number;
  check: CheckResult | null;
  handoff: boolean;
  newVersion: boolean;
  etag: string | null;
  partPath: string;
  finalPath: string;
  clearedBytes: number | null;
  /** The library row this job produced (set when the check matched) or was imported as. */
  libraryModelId: string | null;
  /** False for an unwatched import: the user's own file, never deleted by the app. */
  managed: boolean;
  createdAt: string;
  updatedAt: string;
  /** LABEL only, carried from the program. */
  licenseLabel?: string | null;
  scanFlagged?: boolean;
};

export type StartRequest = {
  programId: string;
  name: string;
  fileName: string;
  url: string;
  expectedSha256: string | null;
  expectedSize: number | null;
  handoff?: boolean;
  newVersion?: boolean;
  licenseLabel?: string | null;
  scanFlagged?: boolean;
};

export type Diagnosis = {
  serverReachable: boolean;
  freeBytes: number;
  remainingBytes: number;
  partialOnDisk: boolean;
};

export type LastCheck = { at: string; version: string; newest?: string | null; downloadUrl?: string | null; installable?: boolean };
export type Prefs = {
  recoveryNotice?: string | null;
  desktopStorageManager?: boolean;
  desktopHfSearch?: boolean;
  desktopPromptPresets?: boolean;
  desktopHardwareRecommendation?: boolean;
  chatWithFiles?: boolean;
  preferMlx?: boolean;
  automaticMlx?: boolean;
  schemaVersion: number;
  updateMode: "auto" | "ask";
  askConfirmShown: boolean;
  downloadsDir: string | null;
  lastSuccessfulCheck: LastCheck | null;
  updateSnooze: { version: string; until: number; count: number } | null;
  lastAutoCheckAt: number;
  automaticUpdateChecksOff?: boolean;
  desktopChatThreads: boolean;
  menuBarQuickAsk?: boolean;
  quickAskShortcut?: string;
  /** Runtime readback, never a saved preference. */
  quickAskRegistered?: boolean;
  quickAskError?: string | null;
  /** Settings > Advanced: the one-minute path is off (default on from 0.2.62; applies next launch). */
  desktopOneMinuteOff?: boolean;
  crashReportsEnabled: boolean;
  /** Proven fit: anonymous signed speed reports after local runs. Default off. */
  provenFitEnabled?: boolean;
  /** Settings > Privacy: share finished downloads is off by default. */
  downloadCompletionsChoiceMade?: boolean;
  downloadCompletionsOff?: boolean;
  localApiEnabled?: boolean;
  localApiToken?: string | null;
  /** Opt-in My models storage (Advanced → More). Default off. */
  desktopMyModelsStorage?: boolean;
};

export type LocalApiStatus = {
  enabled: boolean;
  listening: boolean;
  baseUrl: string | null;
  token: string | null;
  clients: { id: string; addr: string; connectedAt: string; lastPath: string }[];
};

export type SettingsView = {
  prefs: Prefs;
  bundleVersion: string;
  downloadsLocationName: string;
  downloadsFreeBytes: number;
  downloadsTotalBytes: number;
  programsBytes: number;
  programsCount: number;
  upToDate: boolean;
  lastCheckAt: string | null;
  engineLoaded: boolean;
  /** A download is in progress: the folder move is refused until it ends. */
  downloadActive?: boolean;
  osFamily: string;
  machineLabel: string;
};

export type WriteNotApplied = { attempted: string; kept: string; cause: string };

export type Feed = { version: string; whatsnewHeadline?: string | null; url?: string | null; sha256?: string | null; installable: boolean };
export type CheckOutcome = { kind: "upToDate"; newest: string } | { kind: "available"; feed: Feed };
export type CheckError = { kind: "offline" } | { kind: "unreachable"; detail: string } | { kind: "malformed" };
export type UpdateCheckView = {
  outcome: CheckOutcome | null;
  error: CheckError | null;
  checkedAt: string | null;
  bannerAvailable: boolean;
  /** G3-U1: the feed's download URL, else the configured download page; null → no button. */
  downloadUrl?: string | null;
};

export type PickedFolder = { path: string; displayName: string; freeBytes: number };
export type MoveFailCause =
  | { kind: "destFull"; needBytes: number; freeBytes: number }
  | { kind: "destUnwritable" }
  | { kind: "interrupted"; detail: string }
  | { kind: "verifyMismatch"; file: string };
export type MoveError =
  | { kind: "guard" }
  | { kind: "downloadActive" }
  | { kind: "failed"; cause: MoveFailCause; strikes: number; diagnosis: MoveFailCause | null; needBytes: number };
export type MoveProgress = { n: number; m: number; phase: string };
export type MoveReport = { files: number; bytes: number; destination: string };

export type EgressKind = "model-request" | "update-check" | "catalog" | "serve-check" | "download" | "fingerprint-lookup" | "crash-report" | "remote-connection" | "always-on" | "run-report";
export type CrashEntry = {
  id: string;
  kind: "panic" | "js-error" | "unclean-shutdown";
  message: string;
  stack: string;
  note: string;
  capturedAt: string;
  sentAt?: string | null;
};
export type EgressEntry = { ts: string; destination: string; kind: EgressKind; what: string };
/** `kinds` = what this install has actually sent; `kindsKnown` = the network layer's closed vocabulary (the G2 rows are generated from it). */
export type EgressView = { entries: EgressEntry[]; kinds: EgressKind[]; kindsKnown: EgressKind[]; bundleVersion: string };

export type LibraryHealth = { kind: "missing" } | { kind: "ok"; models: number } | { kind: "corrupt"; detail: string };
export type MachineMemory = { bytes: number; gb: number; label: string; osFamily: string };

export const NOT_IN_APP = "NOT_IN_APP";

// ------------------------------------------------------------------ helpers

async function invoke<T>(cmd: string, args?: Record<string, unknown>): Promise<T> {
  const { invoke } = await import("@tauri-apps/api/core");
  return invoke<T>(cmd, args);
}

type Unlisten = () => void;
async function listen<T>(event: string, cb: (payload: T) => void): Promise<Unlisten> {
  if (!isTauri) return () => {};
  const { listen } = await import("@tauri-apps/api/event");
  const un = await listen<T>(event, (e) => cb(e.payload));
  return () => {
    un();
  };
}

// Browser-preview mapping — mirrors catalog.rs (same purpose lines, same quant pick).
function purposeFor(task: string, tags: string[]): string {
  const t = task.toLowerCase();
  const isCode = tags.some((x) => x.includes("code"));
  if ((t === "text-generation" || t === "conversational") && isCode)
    return "Describe what you need. Get code to try. It runs on this device.";
  if (t === "text-generation" || t === "conversational" || t === "text2text-generation")
    return "Chat with it. Ask questions, get explanations, draft anything.";
  if (t === "automatic-speech-recognition") return "Turns speech into written words.";
  if (t === "text-to-image") return "Makes pictures from a few words.";
  if (t === "feature-extraction" || t === "sentence-similarity") return "Helps other models search and sort your documents.";
  return "A catalog model. Check its file and chat support before use.";
}

function quantRank(name: string): number {
  const n = name.toUpperCase();
  if (n.includes("MMPROJ") || n.includes("VOCAB")) return 99;
  const order = ["Q4_K_M", "Q4_K_S", "Q4_0", "Q4_1", "Q5_K_M", "Q5_K_S", "Q5_0", "Q6_K", "Q8_0", "IQ4", "Q3_K", "Q2_K", "F16", "BF16", "F32"];
  const i = order.findIndex((q) => n.includes(q));
  return i < 0 ? 50 : i;
}

export function pickDefaultFile(files: ProgramFile[]): ProgramFile | null {
  const gguf = files.filter((f) => f.format.toLowerCase() === "gguf");
  if (!gguf.length) return null;
  return gguf.slice().sort((a, b) => quantRank(a.path) - quantRank(b.path) || a.sizeBytes - b.sizeBytes)[0];
}

/** Mirrors the Rust parser. A degraded legacy false is never a negative fact. */
export function mapReadiness(row: Record<string, unknown>, envelope: Record<string, unknown> = {}): Readiness {
  if (row.readiness === "ready" || row.readiness === "unknown" || row.readiness === "blocked") return row.readiness;
  const hosting = (row.hosting ?? {}) as Record<string, unknown>;
  const flag = Object.prototype.hasOwnProperty.call(row, "downloadReady") ? row.downloadReady : Object.prototype.hasOwnProperty.call(hosting, "downloadReady") ? hosting.downloadReady : row.downloadReadyHint;
  if (flag === true) return "ready";
  const degraded = [row, envelope].some((v) => v.partial === true || v.degraded === true || v.stale === true);
  return flag === false && !degraded ? "blocked" : "unknown";
}

export function readinessOf(p: Program): Readiness {
  return p.readiness ?? (p.downloadReadyHint ? "ready" : "unknown");
}

/** Prefer repository identity to machine-generated artifact slugs. */
export function modelIdentity(p: Program): string {
  if (p.repo.includes("/") && !p.repo.includes("://")) return p.repo;
  const name = p.name && p.name !== p.id && !p.name.startsWith("hf-model-") ? p.name : "Model";
  return p.owner ? `${p.owner}/${name}` : name;
}

export function sortByReadiness(programs: Program[]): Program[] {
  const rank = { ready: 0, unknown: 1, blocked: 2 };
  return programs.slice().sort((a, b) => rank[readinessOf(a)] - rank[readinessOf(b)]);
}

export function parseBrowserCatalog(d: Record<string, unknown>, query: string | null, machineBytes = 0): Catalog {
    if (!Array.isArray(d.rows)) throw new Error("no rows");
    const rows = d.rows as Record<string, unknown>[];
    if (!rows.length && (d.partial || d.degraded || d.stale || d.retryable)) throw new Error("degraded catalog answer");
    const programs: Program[] = rows
      .filter((x) => typeof x.id === "string" && x.id)
      .map((x) => {
        const tags = Array.isArray(x.tags) ? (x.tags as string[]) : [];
        const task = String(x.task ?? "");
        const hosting = (x.hosting ?? {}) as Record<string, unknown>;
        const sample: ProgramFile[] = (Array.isArray(x.sampleFiles) ? (x.sampleFiles as Record<string, unknown>[]) : [])
          .filter((f) => typeof f.path === "string")
          .map((f) => ({ path: String(f.path), sizeBytes: Number(f.sizeBytes ?? 0), sha256: null, format: String(f.format ?? ""), downloadUrl: null }));
        const def = pickDefaultFile(sample);
        const readiness = mapReadiness(x, d);
        return {
          fileSizeBytes: def && def.sizeBytes > 0 ? def.sizeBytes : null,
          fit: fixtureFit(def?.sizeBytes, machineBytes),
          fileName: def ? def.path : null,
          sampleFiles: sample,
          id: String(x.id),
          name: String(x.name ?? ""),
          owner: String(x.owner ?? ""),
          repo: String(x.repo ?? ""),
          task,
          purpose: typeof x.purpose === "string" && x.purpose.trim() ? x.purpose : purposeFor(task, tags),
          license: String(x.license ?? ""),
          licenseLabel: licenseFromMetadata(x),
          sizeBytes: typeof x.sizeBytes === "number" ? x.sizeBytes : null,
          downloadReadyHint: readiness === "ready",
          readiness,
          stale: x.stale === true || (x.serve_verdict as Record<string, unknown> | undefined)?.freshness === "stale",
          partial: x.partial === true, degraded: x.degraded === true,
          bytesOnStorage: Number(hosting.mirroredFiles ?? 0) > 0 && Number(hosting.mirroredBytes ?? 0) > 0,
          tags,
        };
      });
    const now = Math.floor(Date.now() / 1000);
    return {
      fetchedAt: new Date().toISOString(), fetchedAtEpoch: now,
      total: Number(d.total ?? programs.length), programs: sortByReadiness(programs), query,
      partial: d.partial === true, degraded: d.degraded === true, stale: d.stale === true,
      retryAfterSeconds: typeof d.retryAfterSeconds === "number" ? d.retryAfterSeconds : null,
    };
}

const BROWSER_CATALOG_KEY = "hb.desktop.catalog.v1";
const STALE_AFTER_SECONDS = 24 * 3600;

function validCachedFit(value: unknown): boolean {
  if (value == null) return true;
  if (typeof value !== "object") return false;
  const f = value as Record<string, unknown>;
  const bytes = (v: unknown) => typeof v === "number" && Number.isSafeInteger(v) && v >= 0;
  return typeof f.class === "string" && ["fits", "tight", "tooBig", "unknown"].includes(f.class)
    && (f.needsBytes === null || bytes(f.needsBytes)) && bytes(f.machineBytes);
}

export function validCachedProgram(value: unknown): value is Program {
  if (!value || typeof value !== "object") return false;
  const p = value as Record<string, unknown>;
  const strings = ["id", "name", "owner", "repo", "task", "purpose", "license"];
  const bytes = (v: unknown) => v === null || (typeof v === "number" && Number.isSafeInteger(v) && v >= 0);
  if (!strings.every((key) => typeof p[key] === "string") || !p.id
    || !Array.isArray(p.tags) || !p.tags.every((t) => typeof t === "string")
    || !bytes(p.sizeBytes) || !bytes(p.fileSizeBytes)
    || !(p.fileName === null || typeof p.fileName === "string")
    || typeof p.downloadReadyHint !== "boolean") return false;
  if (p.readiness !== undefined && (typeof p.readiness !== "string" || !["ready", "unknown", "blocked"].includes(p.readiness))) return false;
  for (const key of ["scanFlagged", "bytesOnStorage", "stale", "degraded", "partial"])
    if (p[key] !== undefined && typeof p[key] !== "boolean") return false;
  if (p.licenseLabel !== undefined && typeof p.licenseLabel !== "string") return false;
  if (p.firstSeenEpoch !== undefined && !bytes(p.firstSeenEpoch)) return false;
  if (p.sampleFiles !== undefined && (!Array.isArray(p.sampleFiles) || !p.sampleFiles.every((value) => {
    if (!value || typeof value !== "object") return false;
    const f = value as Record<string, unknown>;
    return typeof f.path === "string" && typeof f.format === "string" && typeof f.sizeBytes === "number" && bytes(f.sizeBytes)
      && (f.sha256 === null || typeof f.sha256 === "string") && (f.downloadUrl === null || typeof f.downloadUrl === "string")
      && (f.scanFlagged === undefined || typeof f.scanFlagged === "boolean") && validCachedFit(f.fit);
  }))) return false;
  if (!validCachedFit(p.fit)) return false;
  return true;
}

export function readBrowserCatalogCache(): Catalog | null {
  try {
    const raw = window.localStorage.getItem(BROWSER_CATALOG_KEY);
    if (!raw) return null;
    const c = JSON.parse(raw) as Catalog;
    if (!c || !Array.isArray(c.programs) || (c.query !== undefined && c.query !== null && c.query !== "")
      || !Number.isSafeInteger(c.fetchedAtEpoch) || c.fetchedAtEpoch < 0
      || typeof c.fetchedAt !== "string" || !Number.isFinite(Date.parse(c.fetchedAt))) return null;
    if ([c.partial, c.degraded, c.stale].some((v) => v !== undefined && typeof v !== "boolean")) return null;
    if (!Number.isFinite(c.total) || c.total < 0) return null;
    const stale = !!c.stale || Date.now() / 1000 - c.fetchedAtEpoch > STALE_AFTER_SECONDS;
    const programs = c.programs.filter(validCachedProgram).map((p) => {
      const readiness = mapReadiness(p as unknown as Record<string, unknown>, { ...c, stale });
      return { ...p, readiness, downloadReadyHint: readiness === "ready" };
    });
    return { ...c, programs: sortByReadiness(programs), stale };
  } catch { return null; }
}

export function writeBrowserCatalogCache(c: Catalog) {
  if (c.query) return;
  try { window.localStorage.setItem(BROWSER_CATALOG_KEY, JSON.stringify(c)); } catch { /* Preview storage may be unavailable. */ }
}

function browserFit(c: Catalog, machineBytes: number): Catalog {
  return { ...c, programs: c.programs.map((p) => ({ ...p, fit: fixtureFit(p.fileSizeBytes, machineBytes) })) };
}

// Only catalog/plan GETs retry busy responses. Each attempt includes body reads
// in its timeout; a long server delay is refused rather than shortened.
async function browserCatalogJson(url: string, onPhase?: (phase: string) => void): Promise<Record<string, unknown>> {
  for (let attempt = 0; ; ++attempt) {
    const controller = new AbortController();
    const timer = setTimeout(() => controller.abort(), 20_000);
    let delay: number;
    try {
      const response = await fetch(url, { signal: controller.signal });
      if (response.ok) return await response.json();
      if (response.status !== 503 || attempt >= 2) throw new Error(`status ${response.status}`);
      const body = await response.json().catch((error: unknown) => {
        if (controller.signal.aborted) throw error;
        return {};
      });
      const advertised = body?.retry_after_s ?? body?.retryAfterSeconds;
      const header = response.headers?.get("Retry-After");
      const seconds = typeof advertised === "number" && Number.isFinite(advertised) && advertised >= 0
        ? advertised : header && /^\d+(?:\.\d+)?$/.test(header) ? Number(header) : 1;
      if (!Number.isFinite(seconds) || seconds > 30) throw new Error("status 503");
      delay = Math.max(1, seconds) * 1000;
    } finally { clearTimeout(timer); }
    onPhase?.(`Busy. Trying again (${attempt + 1}/2)`);
    await new Promise((resolve) => setTimeout(resolve, delay));
  }
}

async function browserCatalog(query: string | null): Promise<CatalogView> {
  let url = `/hb-api/api/v1/search?format=gguf&sort=ready&limit=48&summary=0`;
  if (query && query.trim()) url += `&q=${encodeURIComponent(query.trim())}`;
  try {
    const data = await browserCatalogJson(url);
    const catalog = parseBrowserCatalog(data, query, (await api.machineMemory()).bytes);
    writeBrowserCatalogCache(catalog);
    return { catalog, source: "fresh", stale: !!catalog.stale, offline: false, error: null };
  } catch (e) {
    const saved = !query ? readBrowserCatalogCache() : null;
    const catalog = saved ? browserFit(saved, (await api.machineMemory()).bytes) : null;
    return { catalog, source: catalog ? "cached" : "none", stale: !!catalog?.stale, offline: !navigator.onLine, error: String(e) };
  }
}

async function browserServeCheck(id: string, onPhase: (p: string) => void): Promise<ServeCheck> {
  const d = await browserCatalogJson(`/hb-api/api/v1/artifacts/${encodeURIComponent(id)}/download-plan`, onPhase);
  onPhase("Reaching the download server");
  const check = parseBrowserPlan(d, (await api.machineMemory()).bytes);
  onPhase("Reading the answer");
  return check;
}

export function parseBrowserPlan(d: Record<string, unknown>, machineBytes = 0): ServeCheck {
  const serve = (d.serve ?? {}) as Record<string, unknown>;
  const state = mapReadiness(serve, d);
  const downloadReady = state === "ready";
  const files: ProgramFile[] = ((d.files ?? []) as Record<string, unknown>[])
    .filter((f) => typeof f.path === "string" && f.path)
    .map((f) => {
      const sha = String(f.sha256 ?? "").toLowerCase();
      const url = (f.downloadUrl as string | null) ?? (f.verifiedDownloadUrl as string | null) ?? null;
      return {
        path: String(f.path),
        sizeBytes: Number(f.sizeBytes ?? 0),
        fit: fixtureFit(Number(f.sizeBytes ?? 0), machineBytes),
        sha256: sha.length === 64 ? sha : null,
        format: String(f.format ?? ""),
        downloadUrl: downloadReady ? url : null,
      };
    });
  const defaultFile = pickDefaultFile(files);
  let program: Program | null = null;
  if (d.artifact && typeof d.artifact === "object") {
    const artifact = d.artifact as Record<string, unknown>;
    const repo = typeof artifact.repo === "string" ? artifact.repo : "";
    const identity = repo.split("/");
    if (identity.length === 2 && identity.every(Boolean) && !repo.includes("://")
        && (!artifact.id || artifact.id === d.artifactId)) {
      const task = artifact.task || (["vision", "embedding"].includes(String(artifact.type)) ? artifact.type : "");
      program = parseBrowserCatalog({rows: [{...artifact, task, id: d.artifactId, owner: identity[0], name: identity[1],
        readiness: state, sampleFiles: files}]}, null, machineBytes).programs[0] ?? null;
    }
  }
  return {
    sourcePlan: d as Record<string, unknown>,
    program,
    artifactId: String(d.artifactId ?? ""),
    state,
    downloadReady,
    reasonCodes: Array.isArray(serve.reasonCodes) ? serve.reasonCodes : [],
    byteVerificationStatus: String(serve.byteVerificationStatus ?? ""),
    files,
    defaultFile,
    evaluatedAt: String(serve.evaluatedAt ?? ""),
    licenseLabel: d.artifact && typeof d.artifact === "object" ? licenseFromMetadata(d.artifact as Record<string, unknown>) : null,
  };
}

// ------------------------------------------------------------------ api

export const api = {
  isApp: isTauri,

  async machineMemory(): Promise<MachineMemory> {
    if (isTauri) return invoke<MachineMemory>("machine_memory");
    const dm = (navigator as unknown as { deviceMemory?: number }).deviceMemory ?? 0;
    const ua = navigator.userAgent.toLowerCase();
    const osFamily = ua.includes("mac") ? "macos" : ua.includes("win") ? "windows" : "other";
    return { bytes: dm * 1024 ** 3, gb: dm, label: osFamily === "windows" ? "this PC" : osFamily === "macos" ? "this Mac" : "this device", osFamily };
  },

  /** Saved unfiltered list, including stale data. Never a request. */
  async catalogCached(): Promise<Catalog | null> {
    if (isTauri) return invoke<Catalog | null>("catalog_cached");
    const c = readBrowserCatalogCache();
    return c ? browserFit(c, (await api.machineMemory()).bytes) : null;
  },
  async catalogLoad(query: string | null, force = false): Promise<CatalogView> {
    if (isTauri) return invoke<CatalogView>("catalog_load", { query, force });
    return browserCatalog(query);
  },

  async catalogPage(query: string, mode: "ready" | "all", cursor = 0): Promise<Record<string, unknown>> {
    const path = catalogSearchPath({ query, mode, cursor });
    if (!path) throw new Error("invalid_catalog_query");
    if (isTauri) return invoke("catalog_search_page", { query, mode, cursor });
    // Paged Discover owns retries so its error/recovery state stays visible.
    const controller = new AbortController();
    const timer = setTimeout(() => controller.abort(), 20_000);
    try {
      const response = await fetch(`/hb-api${path}`, { signal: controller.signal });
      const envelope = await response.json().catch(() => ({}));
      if (!response.ok) {
        const advertised = envelope.retryAfterSeconds ?? envelope.retry_after_s ?? Number(response.headers.get("Retry-After"));
        const seconds = typeof advertised === "number" && Number.isFinite(advertised) && advertised >= 0 ? advertised : 0;
        throw new Error(`status ${response.status}; retryAfterSeconds=${seconds}`);
      }
      if (Array.isArray(envelope.rows) && !envelope.rows.length) return envelope;
      return { ...envelope, rows: parseBrowserCatalog(envelope, query, (await api.machineMemory()).bytes).programs };
    } finally { clearTimeout(timer); }
  },

  async resolveRepo(repo: string): Promise<string> {
    const path = resolveRepoSearchUrl(repo);
    if (!path) throw new Error("invalid_model_repo");
    if (isTauri) return invoke("catalog_resolve_repo", { repo });
    const resolved = await browserCatalogJson(`/hb-api${path}`);
    const id = resolved.artifactId ?? resolved.id;
    if (typeof id !== "string" || !id) throw new Error("model_not_resolved");
    return id;
  },

  /** Access facts only (gated or not, the maker's page). Read only when a model can't be downloaded here. */
  async artifactAccess(artifactId: string): Promise<ArtifactAccess> {
    if (isTauri) return projectArtifactAccess(await invoke<unknown>("artifact_access", { artifactId }));
    return projectArtifactAccess(await browserCatalogJson(`/hb-api/api/v1/artifacts/${encodeURIComponent(artifactId)}`));
  },

  async serveCheck(artifactId: string, onPhase: (phase: string) => void): Promise<ServeCheck> {
    if (!isTauri) return browserServeCheck(artifactId, onPhase);
    const un = await listen<{ artifactId: string; phase: string }>("serve://phase", (p) => {
      if (p.artifactId === artifactId) onPhase(p.phase);
    });
    try {
      return await invoke<ServeCheck>("serve_check", { artifactId });
    } finally {
      un();
    }
  },

  async diskPreflight(sizeBytes: number): Promise<Preflight | null> {
    if (!isTauri) return null;
    return invoke<Preflight>("disk_preflight", { sizeBytes });
  },

  downloads: {
    async list(): Promise<Job[]> {
      return isTauri ? invoke<Job[]>("download_list") : [];
    },
    async start(req: StartRequest): Promise<Job> {
      if (!isTauri) throw new Error(NOT_IN_APP);
      return invoke<Job>("download_start", { req });
    },
    pause: (id: string) => (isTauri ? invoke<void>("download_pause", { id }) : Promise.resolve()),
    resume: (id: string) => (isTauri ? invoke<Job | null>("download_resume", { id }) : Promise.resolve(null)),
    cancel: (id: string) => (isTauri ? invoke<void>("download_cancel", { id }) : Promise.resolve()),
    delete: (id: string) => (isTauri ? invoke<boolean>("download_delete", { id }) : Promise.resolve(false)),
    restartFresh: (id: string) => (isTauri ? invoke<Job | null>("download_restart_fresh", { id }) : Promise.resolve(null)),
    recheck: (id: string) => (isTauri ? invoke<Job | null>("download_recheck", { id }) : Promise.resolve(null)),
    diagnose: (id: string) => (isTauri ? invoke<Diagnosis | null>("download_diagnose", { id }) : Promise.resolve(null)),
    /** W4 `Check it` on an unwatched row: the catalog fingerprint → the real check, or checkUnavailable. */
    checkUnwatched: (id: string) => (isTauri ? invoke<Job | null>("downloads_check", { id }) : Promise.resolve(null)),
    revealPath: (path: string) => (isTauri ? invoke<void>("reveal_path", { path }) : Promise.resolve()),
    onJob: (cb: (job: Job) => void) => listen<Job>("download://job", cb),
  },

  async settingsView(): Promise<SettingsView | null> {
    return isTauri ? invoke<SettingsView>("settings_view") : null;
  },
  mlxStatus: () => isTauri
    ? invoke<{ available: boolean; reason?: string }>("desktop_mlx_status")
    : Promise.resolve({ available: false, reason: "native_app_required" }),
  setPreferMlx: (enabled: boolean) => isTauri
    ? invoke<Prefs>("prefs_set_prefer_mlx", { enabled })
    : Promise.reject(new Error(NOT_IN_APP)),
  setAutomaticMlx: (enabled: boolean) => isTauri
    ? invoke<Prefs>("prefs_set_automatic_mlx", { enabled })
    : Promise.reject(new Error(NOT_IN_APP)),
  localApiStatus: () =>
    isTauri
      ? invoke<LocalApiStatus>("local_api_status")
      : Promise.resolve({
          enabled: false,
          listening: false,
          baseUrl: null,
          token: null,
          clients: [],
        }),
  localApiSetEnabled: (enabled: boolean) =>
    isTauri ? invoke<LocalApiStatus>("local_api_set_enabled", { enabled }) : Promise.reject(new Error(NOT_IN_APP)),
  async setMenuBarQuickAsk(enabled: boolean): Promise<{ ok: true; prefs: Prefs } | { ok: false; error: WriteNotApplied }> {
    if (!isTauri) throw new Error(NOT_IN_APP);
    try {
      const prefs = await invoke<Prefs>("prefs_set_menu_bar_quick_ask", { enabled });
      window.dispatchEvent(new Event("hb:menu-bar-quick-ask-changed"));
      return { ok: true, prefs };
    } catch (e) {
      return { ok: false, error: e as WriteNotApplied };
    }
  },
  async setUpdateMode(mode: "auto" | "ask"): Promise<{ ok: true; prefs: Prefs } | { ok: false; error: WriteNotApplied }> {
    if (!isTauri) throw new Error(NOT_IN_APP);
    try {
      return { ok: true, prefs: await invoke<Prefs>("prefs_set_update_mode", { mode }) };
    } catch (e) {
      return { ok: false, error: e as WriteNotApplied };
    }
  },
  async setDesktopChatThreads(enabled: boolean): Promise<{ ok: true; prefs: Prefs } | { ok: false; error: WriteNotApplied }> {
    if (!isTauri) throw new Error(NOT_IN_APP);
    try {
      return { ok: true, prefs: await invoke<Prefs>("prefs_set_desktop_chat_threads", { enabled }) };
    } catch (e) {
      return { ok: false, error: e as WriteNotApplied };
    }
  },
  async prefsGet(): Promise<Prefs> {
    if (!isTauri) throw new Error(NOT_IN_APP);
    const prefs = await invoke<Prefs>("prefs_get");
    if (!prefs.menuBarQuickAsk) return { ...prefs, quickAskRegistered: false, quickAskError: null };
    try {
      const status = await invoke<{ registered: boolean; error: string | null }>("quick_ask_status");
      return { ...prefs, quickAskRegistered: status.registered === true, quickAskError: status.error };
    } catch {
      return { ...prefs, quickAskRegistered: false, quickAskError: "Shortcut status is unavailable. Try again." };
    }
  },
  async setCrashReportsEnabled(enabled: boolean): Promise<{ ok: true; prefs: Prefs } | { ok: false; error: WriteNotApplied }> {
    if (!isTauri) throw new Error(NOT_IN_APP);
    try {
      return { ok: true, prefs: await invoke<Prefs>("prefs_set_crash_reports_enabled", { enabled }) };
    } catch (e) {
      return { ok: false, error: e as WriteNotApplied };
    }
  },
  provenFitAvailable: () => (isTauri ? invoke<boolean>("proven_fit_available").catch(() => false) : Promise.resolve(false)),
  async setProvenFitEnabled(enabled: boolean): Promise<{ ok: true; prefs: Prefs } | { ok: false; error: WriteNotApplied }> {
    if (!isTauri) throw new Error(NOT_IN_APP);
    try {
      return { ok: true, prefs: await invoke<Prefs>("prefs_set_proven_fit_enabled", { enabled }) };
    } catch (e) {
      return { ok: false, error: e as WriteNotApplied };
    }
  },
  crashReportList: () => (isTauri ? invoke<CrashEntry[]>("crash_report_list") : Promise.resolve([])),
  crashReportPreview: (id: string) => (isTauri ? invoke<Record<string, unknown>>("crash_report_preview", { id }) : Promise.reject(new Error(NOT_IN_APP))),
  setAutomaticUpdateChecks: (enabled: boolean) =>
    isTauri ? invoke<Prefs>("prefs_set_automatic_update_checks", { enabled }) : Promise.reject(new Error(NOT_IN_APP)),
  updateCheck: async (background = false) => {
    if (!isTauri) throw new Error(NOT_IN_APP);
    const view = await invoke<UpdateCheckView>("update_check", { background });
    window.dispatchEvent(new Event("hb:update-checked"));
    return view;
  },
  updateAutoCheck: async () => {
    if (!isTauri) return null;
    const view = await invoke<UpdateCheckView | null>("update_auto_check");
    if (view) window.dispatchEvent(new Event("hb:update-checked"));
    return view;
  },
  /** P0-1 signed in-app install — Rust refuses unless release-flags.json `signedUpdater`. */
  updateInstall: () =>
    isTauri ? invoke<{ kind: "upToDate" | "deferred" } | { kind: "installed"; version: string }>("update_install") : Promise.reject(new Error(NOT_IN_APP)),
  onUpdateProgress: (cb: (p: { downloaded: number; total: number | null }) => void) => listen<{ downloaded: number; total: number | null }>("update://progress", cb),
  updateInstallStatus: () => (isTauri ? invoke<string | null>("update_install_status") : Promise.resolve(null)),
  updateRestart: () => (isTauri ? invoke<void>("update_restart") : Promise.reject(new Error(NOT_IN_APP))),
  updateSnooze: (version: string) => (isTauri ? invoke<Prefs>("update_snooze", { version }) : Promise.reject(new Error(NOT_IN_APP))),

  movePickFolder: () => (isTauri ? invoke<PickedFolder | null>("move_pick_folder") : Promise.resolve(null)),
  async moveDownloads(dest: string): Promise<{ ok: true; report: MoveReport } | { ok: false; error: MoveError }> {
    if (!isTauri) throw new Error(NOT_IN_APP);
    try {
      return { ok: true, report: await invoke<MoveReport>("move_downloads", { dest }) };
    } catch (e) {
      return { ok: false, error: e as MoveError };
    }
  },
  moveCancel: () => (isTauri ? invoke<void>("move_cancel") : Promise.resolve()),
  onMoveProgress: (cb: (p: MoveProgress) => void) => listen<MoveProgress>("move://progress", cb),

  egressView: () => (isTauri ? invoke<EgressView>("egress_view") : Promise.resolve<EgressView | null>(null)),

  libraryHealth: () => (isTauri ? invoke<LibraryHealth>("library_health") : Promise.resolve<LibraryHealth>({ kind: "missing" })),
  libraryRepair: () => (isTauri ? invoke<number>("library_repair") : Promise.reject(new Error(NOT_IN_APP))),
  libraryRebuild: () => (isTauri ? invoke<number>("library_rebuild") : Promise.reject(new Error(NOT_IN_APP))),

  revealDownloads: () => (isTauri ? invoke<void>("reveal_downloads") : Promise.resolve()),
  openUrl: async (url: string) => {
    if (isTauri) return invoke<void>("open_url", { url });
    window.open(url, "_blank", "noopener");
  },
};

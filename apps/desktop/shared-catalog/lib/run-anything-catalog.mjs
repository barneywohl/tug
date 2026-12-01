import { desktopCatalogPath } from "./desktop-run-plan.mjs";
import { artifactDownloadPlanUrl, normalizeCatalogSearchInput, resolveRepoSearchUrl } from "./catalog-search-input.mjs";

export const CATALOG_PAGE_LIMIT = 48;
export const CATALOG_MAX_LIMIT = 60;
export const CATALOG_MODES = Object.freeze({ ready: "ready", all: "all" });

/** Stable identity for a single in-flight catalog page (mode + normalized query + cursor). */
export function catalogQueryIdentity({ mode = CATALOG_MODES.ready, query = "", cursor = 0 } = {}) {
  const normalized = normalizeCatalogSearchInput(query);
  const q = normalized.searchQuery || "";
  const cur = Number.isSafeInteger(cursor) && cursor >= 0 ? cursor : 0;
  return `${mode}\0${q}\0${cur}`;
}

/**
 * Existing search APIs only. Ready GGUF uses desktopCatalogPath; All models omits format/sort=ready.
 */
export function catalogSearchPath({
  mode = CATALOG_MODES.ready,
  query = "",
  cursor = 0,
  limit = CATALOG_PAGE_LIMIT,
} = {}) {
  if (typeof query !== "string" || query.length > 512 || /[\x00-\x1f\x7f]/.test(query)
    || ![CATALOG_MODES.ready, CATALOG_MODES.all].includes(mode)) return null;
  const normalized = normalizeCatalogSearchInput(query);
  const q = normalized.searchQuery;
  if (mode === CATALOG_MODES.ready) {
    return desktopCatalogPath({ query: q, cursor, limit });
  }
  if (!Number.isSafeInteger(cursor) || cursor < 0 || !Number.isSafeInteger(limit) || limit < 1 || limit > CATALOG_MAX_LIMIT) {
    return null;
  }
  const params = new URLSearchParams({ summary: "0", limit: String(limit) });
  if (q) params.set("q", q);
  if (cursor) params.set("cursor", String(cursor));
  return `/api/v1/search?${params}`;
}

export function catalogNextCursor(envelope, programsLength, cursor = 0, limit = CATALOG_PAGE_LIMIT) {
  if (!Number.isSafeInteger(cursor) || cursor < 0 || !programsLength) return null;
  if (Object.hasOwn(envelope ?? {}, "nextCursor")) {
    const explicit = envelope.nextCursor;
    const n = typeof explicit === "number" ? explicit : typeof explicit === "string" && /^\d+$/.test(explicit) ? Number(explicit) : NaN;
    return Number.isSafeInteger(n) && n > cursor ? String(n) : null;
  }
  const total = Number(envelope?.total ?? 0);
  const next = cursor + programsLength;
  return programsLength >= limit && Number.isSafeInteger(total) && total > next ? String(next) : null;
}

export function rowCatalogSupportLabel(row = {}) {
  const task = String(row.task || "").toLowerCase();
  const formats = new Set(
    (Array.isArray(row.sampleFiles) ? row.sampleFiles : [])
      .map((f) => String(f?.format || "").toLowerCase())
      .filter(Boolean),
  );
  const readiness = row.readiness === "ready" || row.downloadReady === true || row.downloadReadyHint === true;
  if (row.readiness === "blocked") return { state: "blocked", label: "Not available to download" };
  if (task.includes("embedding") || task.includes("feature-extraction") || task === "sentence-similarity") return { state: "embedding", label: "Embeddings only" };
  if (readiness && formats.has("gguf")) return { state: "ready", label: "GGUF ready to download" };
  if (formats.has("safetensors") && !formats.has("gguf")) return { state: "needs_mlx", label: "No supported chat runtime for these files" };
  if (row.readiness === "blocked") return { state: "blocked", label: "Not available to download" };
  return { state: "unknown", label: "Chat support has not been checked for this file" };
}

/** Keep an explicit deep-linked row without dropping the active search list. */
export function mergeProgramsWithExactTarget(programs = [], target = null) {
  if (!target?.id) return programs;
  if (programs.some((p) => p.id === target.id)) return programs;
  return [target, ...programs];
}

export function createCatalogSearchController() {
  let generation = 0;
  return {
    bumpGeneration() {
      generation += 1;
      return generation;
    },
    currentGeneration() {
      return generation;
    },
    isCurrent(gen) {
      return gen === generation;
    },
  };
}

const emptyPage = () => ({
  rows: [],
  total: 0,
  partial: false,
  degraded: false,
  stale: false,
  retryAfterSeconds: null,
  nextCursor: null,
});

/**
 * Apply a search response to catalog list state. Drops stale generations and
 * distinguishes zero matches from degraded/offline empty envelopes.
 */
export function reduceCatalogListState(state, action) {
  const base = state ?? {
    mode: CATALOG_MODES.ready,
    query: "",
    cursor: 0,
    pages: [],
    total: 0,
    nextCursor: null,
    identity: catalogQueryIdentity({ mode: CATALOG_MODES.ready, query: "", cursor: 0 }),
    generation: 0,
    loading: false,
    error: null,
    offline: false,
    exactTarget: null,
    lastGood: null,
    savedPages: {},
  };
  switch (action.type) {
    case "search_start": {
      const same = (action.mode ?? base.mode) === base.mode && (action.query ?? "") === base.query;
      const key = catalogQueryIdentity({ mode: action.mode ?? base.mode, query: action.query ?? "" });
      const saved = base.savedPages?.[key] ?? (same ? base.lastGood : null);
      return {
        ...base,
        mode: action.mode ?? base.mode,
        query: action.query ?? "",
        cursor: 0,
        pages: saved?.pages ?? [],
        total: saved?.total ?? 0,
        nextCursor: saved?.nextCursor ?? null,
        partial: false, degraded: false, stale: false, offline: false, savedAt: null,
        identity: catalogQueryIdentity({ mode: action.mode ?? base.mode, query: action.query ?? "", cursor: 0 }),
        generation: action.generation,
        loading: true,
        error: null,
        lastGood: saved,
      };
    }
    case "page_start":
      return { ...base, cursor: action.cursor ?? 0, generation: action.generation, loading: true, error: null };
    case "search_success": {
      if (action.generation !== base.generation) return base;
      const envelope = action.envelope ?? {};
      if (!Array.isArray(envelope.rows)) return reduceCatalogListState(base, { type: "search_failure", generation: base.generation, error: "invalid_catalog_response" });
      const rows = envelope.rows;
      const isFirstPage = (action.cursor ?? 0) === 0;
      const pages = [...new Map((isFirstPage ? rows : [...(base.pages ?? []), ...rows]).map(row => [row.id, row])).values()];
      const total = Number(envelope.total ?? pages.length);
      const nextCursor = catalogNextCursor(envelope, rows.length, action.cursor ?? 0, action.limit ?? CATALOG_PAGE_LIMIT);
      const page = {
        rows,
        total,
        partial: envelope.partial === true,
        degraded: envelope.degraded === true,
        stale: envelope.stale === true,
        retryAfterSeconds: envelope.retryAfterSeconds ?? null,
        nextCursor,
      };
      const uncertain = page.partial || page.degraded || page.stale;
      const good = uncertain ? base.lastGood : { ...page, pages };
      const visible = uncertain && !rows.length && good ? good.pages : pages;
      const key = catalogQueryIdentity({ mode: base.mode, query: base.query });
      const savedPages = { ...base.savedPages };
      if (!uncertain) {
        savedPages[key] = good;
        while (Object.keys(savedPages).length > 20) delete savedPages[Object.keys(savedPages)[0]];
      }
      return {
        ...base,
        pages: visible,
        savedAt: typeof envelope.savedAt === "string" ? envelope.savedAt : null,
        partial: page.partial, degraded: page.degraded, stale: page.stale,
        total: uncertain && !rows.length && good ? (good.total ?? visible.length) : total,
        nextCursor: uncertain && !rows.length && good ? good.nextCursor : nextCursor,
        loading: false,
        error: null,
        offline: false,
        lastGood: good, savedPages,
      };
    }
    case "search_failure": {
      if (action.generation !== base.generation) return base;
      const cached = base.lastGood;
      if (cached?.pages?.length) {
        return {
          ...base,
          pages: cached.pages,
          total: cached.total ?? cached.pages.length,
          loading: false,
          error: action.error ?? "catalog_error",
          offline: action.offline === true,
        };
      }
      return {
        ...base,
        pages: [],
        loading: false,
        error: action.error ?? "catalog_error",
        offline: action.offline === true,
      };
    }
    case "remember_exact":
      return { ...base, exactTarget: action.target ?? null };
    case "clear_exact":
      return { ...base, exactTarget: null };
    default:
      return base;
  }
}

/** Surface kind for UI copy and tests (zero vs offline vs degraded vs rows). */
export function initialCatalogListState(mode = CATALOG_MODES.ready) {
  return reduceCatalogListState(null, {
    type: "search_start",
    mode,
    query: "",
    generation: 0,
  });
}

export function classifyCatalogSurface(state) {
  if (!state || state.loading) return "loading";
  const rows = state.pages ?? [];
  const hasQuery = Boolean(normalizeCatalogSearchInput(state.query).searchQuery);
  if (state.stale || state.savedAt) return "degraded";
  if ((state.partial || state.degraded) && !rows.length && state.lastGood) return "degraded";
  if (state.error && !rows.length) {
    if (state.offline) return "offline";
    if (state.lastGood) return "degraded";
    return "failure";
  }
  if (state.error && rows.length) return "degraded";
  if (!rows.length && hasQuery) return "zero";
  if (!rows.length) return "empty";
  return "rows";
}

export async function resolveExactCatalogTarget({ repo, fetchJson }) {
  const normalized = normalizeCatalogSearchInput(repo);
  const resolveUrl = resolveRepoSearchUrl(normalized.repo);
  if (!resolveUrl || typeof fetchJson !== "function") return null;
  const resolved = await fetchJson(resolveUrl);
  const artifactId = resolved?.artifactId ?? resolved?.id ?? resolved?.artifact?.id;
  if (!artifactId) return null;
  const planUrl = artifactDownloadPlanUrl(artifactId);
  if (!planUrl) return null;
  const plan = await fetchJson(planUrl);
  const artifact = plan?.artifact ?? {};
  return {
    id: String(artifactId),
    repo: String(artifact.repo ?? normalized.repo),
    owner: String(artifact.owner ?? normalized.owner ?? ""),
    name: String(artifact.name ?? normalized.name ?? ""),
    task: String(artifact.task ?? ""),
    readiness: plan?.serve?.readiness ?? "unknown",
    downloadReadyHint: plan?.serve?.downloadReady === true,
    sampleFiles: Array.isArray(plan?.files) ? plan.files : [],
    fromExactResolve: true,
  };
}

export function projectCatalogRows(state, { mapRow = (r) => r } = {}) {
  const rows = (state?.pages ?? []).map(mapRow);
  return mergeProgramsWithExactTarget(rows, state?.exactTarget);
}

export { normalizeCatalogSearchInput, resolveRepoSearchUrl, artifactDownloadPlanUrl, emptyPage };

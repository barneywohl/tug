export const CATALOG_PAGE_LIMIT: number;
export const CATALOG_MAX_LIMIT: number;
export const CATALOG_MODES: Readonly<{ ready: "ready"; all: "all" }>;

export type CatalogListState = {
  mode: string;
  query: string;
  cursor: number;
  pages: Record<string, unknown>[];
  total: number;
  nextCursor: string | null;
  identity: string;
  generation: number;
  loading: boolean;
  error: string | null;
  offline: boolean;
  exactTarget: Record<string, unknown> | null;
  savedAt?: string | null;
  savedPages?: Record<string, { pages: Record<string, unknown>[]; total?: number; nextCursor?: string | null } | null>;
  partial?: boolean;
  degraded?: boolean;
  stale?: boolean;
  lastGood: { pages: Record<string, unknown>[]; total?: number; nextCursor?: string | null } | null;
};

export function catalogQueryIdentity(input?: { mode?: string; query?: string; cursor?: number }): string;
export function catalogSearchPath(input?: { mode?: string; query?: string; cursor?: number; limit?: number }): string | null;
export function catalogNextCursor(envelope: Record<string, unknown>, programsLength: number, cursor?: number, limit?: number): string | null;
export function rowCatalogSupportLabel(row?: Record<string, unknown>): { state: string; label: string };
export function mergeProgramsWithExactTarget<T extends { id: string }>(programs?: T[], target?: T | null): T[];
export function createCatalogSearchController(): {
  bumpGeneration(): number;
  currentGeneration(): number;
  isCurrent(gen: number): boolean;
};
export function reduceCatalogListState(state: CatalogListState | null, action: Record<string, unknown>): CatalogListState;
export function initialCatalogListState(mode?: string): CatalogListState;
export function classifyCatalogSurface(state: CatalogListState | null): string;
export function resolveExactCatalogTarget(input: { repo: string; fetchJson: (url: string) => Promise<Record<string, unknown>> }): Promise<Record<string, unknown> | null>;
export function projectCatalogRows(state: CatalogListState, options?: { mapRow?: (row: Record<string, unknown>) => Record<string, unknown> }): Record<string, unknown>[];
export function normalizeCatalogSearchInput(input?: string): import("./catalog-search-input.d.mts").CatalogSearchInput;
export function resolveRepoSearchUrl(repo: string): string | null;
export function artifactDownloadPlanUrl(artifactId: string): string | null;
export function emptyPage(): Record<string, unknown>;

export type CatalogSearchInput = {
  raw: string;
  kind: string;
  repo: string;
  owner: string;
  name: string;
  searchQuery: string;
  supported: boolean;
};

export function normalizeCatalogSearchInput(input?: string): CatalogSearchInput;
export function resolveRepoSearchUrl(repo: string): string | null;
export function artifactDownloadPlanUrl(artifactId: string): string | null;

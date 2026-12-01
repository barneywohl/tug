export type MachineFacts = {
  osFamily?: string;
  memoryGb?: number;
  chip?: string;
  accelerator?: string;
  gpuLibsPresent?: boolean;
};

export type RecommendationPick = {
  artifactId?: string;
  id?: string;
  repo?: string;
  name?: string;
  why?: string;
  memory?: {
    fitTier?: string;
    recommendedFile?: { path?: string; quant?: string };
  };
};

export function machineFactsToHardwareQuery(facts?: MachineFacts): string | null;
export function findModelChatUrl(baseUrl: string, hardwareQuery: string | null, osFamily?: string): string | null;
export function paceLabel(fitTier?: string): string;
export function formatBestHeadline(machineLabel: string, pick?: RecommendationPick | null): string | null;
export function formatWhyLine(doc: unknown, pick?: RecommendationPick | null): string | null;
export function collectAlternativePicks(doc: unknown, best?: RecommendationPick | null): (RecommendationPick & { slot: string })[];
export function formatAlternativeLine(pick?: RecommendationPick | null): string;
export function projectDesktopRecommendation(doc: unknown, machineLabel: string): {
  hardwareQuery: string | null;
  headline: string | null;
  why: string | null;
  best: RecommendationPick | null;
  alternatives: (RecommendationPick & { slot: string })[];
  degraded: boolean;
  guidance: unknown[];
};

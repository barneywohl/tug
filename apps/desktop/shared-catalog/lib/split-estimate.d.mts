export type SplitPart = { bytes: number; backend: string; chip?: string; unifiedMemory?: boolean };
export type SplitEstimate = { lowTokS: number; highTokS: number; limit: "memory" | "network"; slowLane: true };
export function effectiveGbps(backend: string, chip?: string, unified?: boolean): [number, number];
export function estimateSplit(parts: SplitPart[], linkMbps: number | null | undefined, rttMs?: number | null): SplitEstimate | null;
export function partsForPlan(modelBytes: number, layers: number[], machines: { backend: string; chip?: string; unifiedMemory?: boolean }[]): SplitPart[];
export function speedWords(e: SplitEstimate): string;
export const AUTO_SPLIT_FLOOR_TOK_S: number;

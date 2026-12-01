// A download confirmation applies only to the immediately opened library row.
// It is deliberately in memory: a restart or a different model requires review.
let confirmedModel: string | null = null;
export function confirmSharedHandoff(modelId: string): void { confirmedModel = modelId; }
export function hasSharedHandoff(modelId: string): boolean { return confirmedModel === modelId; }
export function takeSharedHandoff(modelId: string): boolean {
  const confirmed = confirmedModel === modelId;
  confirmedModel = null;
  return confirmed;
}

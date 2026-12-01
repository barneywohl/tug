export type CommunityLinks = { source: string; issues: string; privacy: string };
export function communityLinks(config?: { repo?: string; privacy?: string }): CommunityLinks | null;
export function claimStarCard(storage: Pick<Storage, "getItem" | "setItem">, answerId: string): boolean;
export function rememberStarAction(storage: Pick<Storage, "setItem">, action: "star" | "not-now" | "never"): void;

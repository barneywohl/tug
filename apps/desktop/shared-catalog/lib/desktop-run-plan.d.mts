export const DESKTOP_RUN_PLAN_SCHEMA: string;
export type DesktopChatRunResult = {
  schemaVersion: string;
  status: string;
  reason: string;
  selection: Record<string, unknown> | null;
};
export function desktopCatalogPath(options?: { query?: string; cursor?: number; limit?: number }): string | null;
export function planDesktopChatRun(options?: Record<string, unknown>): DesktopChatRunResult;


/** Start virtualizing above this many rows (T3 lesson #8 style bound). */
export const VIRTUALIZE_MIN_ROWS = 24;

const EST_ROW_PX = 96;
const OVERSCAN = 4;

export type VisibleSlice = { start: number; end: number; topSpacer: number; bottomSpacer: number };

/** Which message indices to mount for the current scroll position. */
export function visibleMessageSlice(
  messageCount: number,
  scrollTop: number,
  viewportHeight: number,
): VisibleSlice {
  if (messageCount <= VIRTUALIZE_MIN_ROWS) {
    return { start: 0, end: messageCount, topSpacer: 0, bottomSpacer: 0 };
  }
  const totalH = messageCount * EST_ROW_PX;
  const start = Math.max(0, Math.floor(scrollTop / EST_ROW_PX) - OVERSCAN);
  const visibleRows = Math.ceil(viewportHeight / EST_ROW_PX) + OVERSCAN * 2;
  const end = Math.min(messageCount, start + visibleRows);
  const topSpacer = start * EST_ROW_PX;
  const bottomSpacer = Math.max(0, totalH - end * EST_ROW_PX);
  return { start, end, topSpacer, bottomSpacer };
}

export function estimateTranscriptHeight(messageCount: number): number {
  return messageCount * EST_ROW_PX;
}

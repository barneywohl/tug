/**
 * tug-ux-polish-op12 (18 Nov 2026): everyday-flow polish that changes behaviour or layout.
 * Compiled in only when the build sets VITE_HB_TUG_UX_POLISH_1118=1. Default off.
 * Pure copy and icon fixes are not gated; see REPORT.md in the lane folder.
 */
export const uxPolishOn = (): boolean => import.meta.env.VITE_HB_TUG_UX_POLISH_1118 === '1';

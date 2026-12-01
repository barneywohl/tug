/**
 * One palette for every Tug visual. Colors are resolved to plain hex here (not
 * CSS variables) so an exported SVG or PNG looks exactly like the screen.
 *
 * Categorical order validated with the dataviz palette checker (28 Nov 2026):
 * light and dark both pass lightness band, chroma floor, adjacent CVD and
 * normal-vision separation; the first three slots also pass all-pairs, so
 * scatter and maps use at most three hues. Light slots 4 and 5 sit under 3:1
 * contrast: every chart that uses them also has a legend, direct labels or the
 * data table (the relief rule).
 */
export type ThemeName = 'light' | 'dark';

export type VisualTheme = {
  name: ThemeName;
  bg: string; surface: string; sunk: string;
  ink: string; ink2: string; muted: string;
  grid: string; axis: string;
  accent: string;
  series: readonly string[];
  /** Sequential teal, near-surface to strong. For heatmaps and maps. */
  seq: readonly string[];
  good: string; bad: string;
  font: string; display: string;
};

const FONT = '"DM Sans", Inter, ui-sans-serif, system-ui, -apple-system, "Segoe UI", sans-serif';
const DISPLAY = 'Outfit, "DM Sans", Inter, ui-sans-serif, system-ui, sans-serif';

export const THEMES: Record<ThemeName, VisualTheme> = {
  light: {
    name: 'light', bg: '#ffffff', surface: '#f5f5f8', sunk: '#ececf1',
    ink: '#101014', ink2: '#3d3d48', muted: '#62626e', grid: '#ebebf0', axis: '#c9c9d3', accent: '#17636b',
    series: ['#008f8c', '#eb6834', '#6250d6', '#eda100', '#e87ba4', '#008300', '#2a78d6', '#e34948'],
    seq: ['#e6f4f3', '#c2e6e3', '#93d3ce', '#5fbcb6', '#2f9f9a', '#16807c', '#0b625f', '#05433f'],
    good: '#0f7b4f', bad: '#c2362f', font: FONT, display: DISPLAY,
  },
  dark: {
    name: 'dark', bg: '#101112', surface: '#17181a', sunk: '#1e1f22',
    ink: '#f4f4f6', ink2: '#ceced6', muted: '#a3a3b0', grid: '#26272c', axis: '#44444f', accent: '#4fb3bb',
    series: ['#199e98', '#d95926', '#9085e9', '#c98500', '#d55181', '#008300', '#3987e5', '#e66767'],
    seq: ['#14292a', '#123c3c', '#105250', '#0f6a66', '#16847e', '#2ba198', '#5cc1b8', '#9de0d8'],
    good: '#3fd68f', bad: '#ff7a70', font: FONT, display: DISPLAY,
  },
};

export const seriesColor = (t: VisualTheme, i: number) => t.series[i % t.series.length];

/** A sequential step for v in [lo, hi]. */
export function seqColor(t: VisualTheme, v: number, lo: number, hi: number): string {
  const f = hi > lo ? (v - lo) / (hi - lo) : 1;
  return t.seq[Math.max(0, Math.min(t.seq.length - 1, Math.round(f * (t.seq.length - 1))))];
}

/** Text that sits inside a filled cell: white or near-black by the fill's luminance, same in both themes. */
export function inkOn(hex: string): string {
  const n = parseInt(hex.slice(1), 16);
  const lin = (c: number) => { const s = c / 255; return s <= 0.03928 ? s / 12.92 : ((s + 0.055) / 1.055) ** 2.4; };
  const L = 0.2126 * lin(n >> 16 & 255) + 0.7152 * lin(n >> 8 & 255) + 0.0722 * lin(n & 255);
  return L > 0.33 ? '#101014' : '#ffffff';
}

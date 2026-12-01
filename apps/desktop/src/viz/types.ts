/** Compact JSON contract for model-authored charts. Unknown input goes through validateVizSpec. */
export const CHART_TYPES = ['bar', 'line', 'area', 'scatter', 'donut', 'heatmap', 'timeline', 'table', 'big-number', 'flow'] as const;
export type ChartType = typeof CHART_TYPES[number];
export type VizType = ChartType | 'auto';
export type VizTheme = 'light' | 'dark';
export type Cell = string | number | null;
export interface Series { name: string; values: (number | null)[] }
export interface Point { x: number; y: number; label: string; series: string }
export interface TimelineEvent { label: string; start: string; end?: string; detail?: string }
export interface Metric { label: string; value: number | null; unit?: string; change?: number }
export interface FlowNode { id: string; label: string; detail?: string }
export interface FlowLink { from: string; to: string; label?: string }
export interface Highlight { label?: string; index?: number; series?: string; text: string }
export interface VizData {
  labels?: string[];
  series?: Series[];
  points?: Point[];
  columns?: string[];
  rows?: Cell[][];
  events?: TimelineEvent[];
  metrics?: Metric[];
  nodes?: FlowNode[];
  links?: FlowLink[];
}
export interface VizSpec {
  type: VizType;
  title?: string;
  subtitle?: string;
  units?: string;
  sourceNote?: string;
  highlights?: Highlight[];
  data: VizData;
}
export interface NormalizedVizSpec extends Omit<VizSpec, 'type' | 'title' | 'highlights'> {
  type: ChartType;
  title: string;
  highlights: Highlight[];
}
export interface ValidationResult {
  spec: NormalizedVizSpec;
  /** Repairs and truncations, suitable for logs or an optional editor. */
  warnings: string[];
}
export interface RenderOptions {
  theme?: VizTheme;
  /** Disclosure for exports of estimated values. */
  estimate?: boolean;
  /** Logical SVG width, 320..1600. Height is content-driven. */
  width?: number;
}
export interface PngOptions extends RenderOptions {
  /** Raster scale, 1..4. Defaults to 2. */
  scale?: number;
}

/**
 * Tug visual spec v1: the one shape every Tug chart and diagram is drawn from.
 *
 * The model writes loose JSON in a ```chart fence. normalize.ts turns that into
 * one of these, or a list of plain reasons it could not. Nothing here is ever
 * made up: a value the model did not give stays null and draws as a gap.
 */

export const KINDS = ['bar', 'line', 'area', 'scatter', 'pie', 'donut', 'heatmap', 'table', 'kpi', 'timeline', 'flow', 'map'] as const;
export type Kind = typeof KINDS[number];

export type Series = { name: string; values: (number | null)[] };
export type Point = { x: number; y: number; label?: string; series: string; size?: number };
export type Cell = string | number | null;
export type Column = { name: string; numeric: boolean; unit?: string };
/** change is shown in changeUnit: '%' only when the model said percent; otherwise as written. */
export type Metric = { label: string; value: number | null; unit?: string; change?: number; changeUnit?: string; changeLabel?: string; trend?: (number | null)[]; goodWhen?: 'up' | 'down' };
export type TimelineEvent = { label: string; start: number; end?: number; group?: string; detail?: string };
export type FlowNode = { id: string; label: string; detail?: string };
export type FlowEdge = { from: string; to: string; label?: string };
export type MapValue = { code: string; name: string; value: number | null };

type Common = {
  title?: string;
  /** One line under the title: the takeaway or what is measured. */
  subtitle?: string;
  /** Short unit for values: a currency sign goes before the number, anything else after it. */
  unit?: string;
  /** Where the numbers came from, shown under the chart. */
  source?: string;
  /** The model said these numbers are estimates: the card shows an Estimate badge. */
  estimate?: boolean;
};

export type CartesianSpec = Common & {
  kind: 'bar' | 'line' | 'area';
  labels: string[];
  series: Series[];
  stacked: boolean;
  horizontal: boolean;
  xLabel?: string;
  yLabel?: string;
  /** Labels are dates or periods: time reads left to right. */
  temporal: boolean;
};
export type ScatterSpec = Common & { kind: 'scatter'; points: Point[]; xLabel?: string; yLabel?: string; xUnit?: string };
export type PieSpec = Common & { kind: 'pie' | 'donut'; labels: string[]; values: (number | null)[] };
export type HeatmapSpec = Common & { kind: 'heatmap'; rows: string[]; columns: string[]; values: (number | null)[][] };
export type TableSpec = Common & { kind: 'table'; columns: Column[]; rows: Cell[][] };
export type KpiSpec = Common & { kind: 'kpi'; metrics: Metric[] };
export type TimelineSpec = Common & { kind: 'timeline'; events: TimelineEvent[]; dateOnly: boolean };
export type FlowSpec = Common & { kind: 'flow'; nodes: FlowNode[]; edges: FlowEdge[]; direction: 'LR' | 'TB' };
export type MapSpec = Common & { kind: 'map'; region: 'us-states'; values: MapValue[] };

export type VisualSpec = CartesianSpec | ScatterSpec | PieSpec | HeatmapSpec | TableSpec | KpiSpec | TimelineSpec | FlowSpec | MapSpec;

export type NormalizeResult =
  | { ok: true; spec: VisualSpec; /** Plain sentences: what was repaired. Shown on request, never hidden. */ warnings: string[] }
  | { ok: false; errors: string[] };

/** Hard limits. Past these the extra items are dropped with a warning. */
export const LIMITS = {
  source: 40_000,
  categories: 120,
  series: 8,
  points: 600,
  tableRows: 200,
  tableColumns: 10,
  metrics: 8,
  trend: 60,
  events: 40,
  nodes: 30,
  edges: 60,
  heatRows: 30,
  heatColumns: 40,
  text: 80,
  title: 120,
};

export const KIND_NAMES: Record<Kind, string> = {
  bar: 'Bar chart', line: 'Line chart', area: 'Area chart', scatter: 'Scatter plot', pie: 'Pie chart', donut: 'Donut chart',
  heatmap: 'Heatmap', table: 'Table', kpi: 'Key numbers', timeline: 'Timeline', flow: 'Flow', map: 'Map',
};

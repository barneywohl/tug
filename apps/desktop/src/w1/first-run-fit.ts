import { fitOf, type Fit } from "../lib/fit";

/** First-run picks need measured RAM and a known default file, never repo bytes. */
export function firstRunFits(row: { fileSizeBytes: number | null; fit?: Fit | null }, physicalMemoryBytes: number): boolean {
  const bytes = row.fileSizeBytes;
  return Number.isFinite(physicalMemoryBytes) && physicalMemoryBytes > 0
    && typeof bytes === "number" && Number.isFinite(bytes) && bytes > 0
    && bytes <= 0.6 * physicalMemoryBytes
    && fitOf(row, physicalMemoryBytes).class === "fits";
}

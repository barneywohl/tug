/**
 * The shared fit object (handoff §5.1) — read-only on this side.
 *
 * ONE place computes fit: the Rust `fit.rs`. The command layer attaches a
 * `fit` to every catalog row (`Program.fit`) and every serve-check file
 * (`ProgramFile.fit`); `fit_for_size` answers for any other size. No surface
 * computes its own fit — they call `fitOf` to READ what the core said.
 */
export type FitClass = "fits" | "tight" | "streams" | "cluster" | "tooBig" | "unknown";

export type Fit = {
  class: FitClass;
  needsBytes: number | null;
  machineBytes: number;
};

/** Read the core's fit off a row; with none attached the honest answer is unknown. */
export function fitOf(row: { fit?: Fit | null } | null | undefined, machineBytes = 0): Fit {
  return row?.fit ?? { class: "unknown", needsBytes: null, machineBytes };
}

/**
 * Browser preview and review fixtures (`#/dev2`): mirrors `fit.rs` so a fixture program can
 * carry a fit the way a real row from the core does. The browser bridge attaches it once; surfaces only read it.
 */
export function fixtureFit(fileBytes: number | null | undefined, machineBytes: number): Fit {
  const needs = fileBytes && fileBytes > 0 ? Math.ceil(fileBytes * 5 / 3) : null;
  if (!needs || machineBytes <= 0) return { class: "unknown", needsBytes: needs, machineBytes };
  return { class: fileBytes! * 5 <= machineBytes * 3 ? "fits" : "tooBig", needsBytes: needs, machineBytes };
}

export function filterFits<T extends { fit?: Fit | null }>(rows: T[]): T[] {
  return rows.filter((p) => fitOf(p).class === "fits");
}

/** A core fit is positive only while its exact file still fits this detail's machine. */
export function exactFileFit(row: Parameters<typeof fitOf>[0], fileBytes: number | null | undefined, machineBytes: number) {
  const fit = fitOf(row, machineBytes);
  if (fit.class !== "fits") return fit;
  if (!fileBytes || fileBytes < 0 || !Number.isFinite(fileBytes) || machineBytes <= 0) {
    return { ...fit, class: "unknown" as const, needsBytes: null, machineBytes };
  }
  const needsBytes = Math.ceil(fileBytes / 0.6);
  return {
    ...fit,
    class: fileBytes <= machineBytes * 0.6 ? "fits" as const : "tooBig" as const,
    needsBytes,
    machineBytes,
  };
}

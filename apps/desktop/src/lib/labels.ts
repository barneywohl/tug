/**
 * Licence + scan-flag LABEL lines (founder display policy 2026-09-29/30, SF-1).
 * Information only: nothing here decides whether a Download button exists.
 *
 * Order (SF-1 locked stack): the scan flag takes the STATUS slot (instead of
 * "Checked — ready to download."), its mechanism line under it, then the licence
 * line on its own line. The flag never shares a line with the licence.
 */
import { W2 } from "./locks-w2w5";

export type LabelLine = { kind: "scanFlag" | "scanMechanism" | "license"; text: string };

/** SPDX spelling for display. Unrecognised publisher IDs stay verbatim. */
export function normalizeLicense(id: string | null | undefined, name?: string | null): string {
  const value = (id ?? "").trim();
  const lower = value.toLowerCase();
  if (!value || lower === "unknown" || (lower === "other" && !name?.trim())) return W2.LICENSE_UNKNOWN;
  if (lower === "other") return name!.trim();
  const known: Record<string, string> = {
    mit: "MIT", "apache-2.0": "Apache-2.0", "gpl-3.0": "GPL-3.0", "gpl-2.0": "GPL-2.0",
    "gpl-3.0-only": "GPL-3.0-only", "gpl-3.0-or-later": "GPL-3.0-or-later",
    "agpl-3.0": "AGPL-3.0", "lgpl-3.0": "LGPL-3.0", "bsd-2-clause": "BSD-2-Clause",
    "bsd-3-clause": "BSD-3-Clause", "cc-by-4.0": "CC-BY-4.0", "cc-by-sa-4.0": "CC-BY-SA-4.0",
    "cc-by-nc-4.0": "CC-BY-NC-4.0", "cc0-1.0": "CC0-1.0", "mpl-2.0": "MPL-2.0",
    "llama-3.2": "Llama-3.2", "llama-3.1": "Llama-3.1", "llama-3": "Llama-3",
  };
  return known[lower] ?? (/^llama[23]\./i.test(value) ? value[0].toUpperCase() + value.slice(1) : value);
}
export function licenseLine(label: string | null | undefined): string {
  const value = (label ?? "").trim();
  if (value === "No license listed") return W2.LICENSE_UNKNOWN;
  return normalizeLicense(value.replace(/^License:\s*/i, ""));
}
export function isLicenseUnknown(label: string | null | undefined): boolean {
  return licenseLine(label) === W2.LICENSE_UNKNOWN;
}
export function licenseFromMetadata(row: {license?: unknown; licenseLabel?: unknown; licenseName?: unknown}): string {
  const id = typeof row.license === "string" ? row.license : "";
  const label = typeof row.licenseLabel === "string" ? licenseLine(row.licenseLabel) : "";
  const name = typeof row.licenseName === "string" ? row.licenseName : label && label !== W2.LICENSE_UNKNOWN ? label : null;
  return id.trim() ? normalizeLicense(id, name) : label || W2.LICENSE_UNKNOWN;
}
export function licenseCounts(programs: { license?: string; licenseLabel?: string }[]): [string, number][] {
  const counts = new Map<string, number>();
  for (const p of programs) { const license = licenseFromMetadata(p); counts.set(license, (counts.get(license) ?? 0) + 1); }
  return [...counts].sort(([a], [b]) => a.localeCompare(b));
}

export function scanLines(scanFlagged: boolean | null | undefined): LabelLine[] {
  return scanFlagged
    ? [
        { kind: "scanFlag", text: W2.SCAN_FLAGGED },
        { kind: "scanMechanism", text: W2.SCAN_MECHANISM },
      ]
    : [];
}

export function labelLines(licenseLabel: string | null | undefined, scanFlagged: boolean | null | undefined): LabelLine[] {
  return [...scanLines(scanFlagged), { kind: "license", text: licenseLine(licenseLabel) }];
}

/** The two label fields a download start carries into the job and the Library. */
export function labelsForStart(p: { licenseLabel?: string | null; scanFlagged?: boolean | null }, fileFlagged?: boolean | null) {
  return { licenseLabel: p.licenseLabel ? licenseLine(p.licenseLabel) : null, scanFlagged: !!(p.scanFlagged || fileFlagged) };
}

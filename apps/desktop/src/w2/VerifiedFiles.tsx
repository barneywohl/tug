import type { ServeCheck } from "../lib/bridge";
import { fmtGb } from "../lib/format";

/** Fresh catalog fingerprints, including files other than an installed default. */
export function VerifiedFiles({ check }: { check: ServeCheck }) {
  const files = check.downloadReady ? check.files.filter(f => f.downloadUrl && /^[a-f0-9]{64}$/i.test(f.sha256 ?? "")) : [];
  return <section className="hf-verified-files" data-testid="hf-verified-files" aria-label="Verified catalog files">
    <h2>Verified catalog files</h2>
    <p className="quiet">Expand a file to see its SHA-256 fingerprint. A matching fingerprint confirms unchanged bytes; chat support is checked separately.</p>
    {files.length ? files.map(f => <details className="hf-file" key={f.path}>
      <summary><span>{f.path}</span><span>{fmtGb(f.sizeBytes)}</span></summary>
      <p className="mono storage-path">SHA-256: {f.sha256}</p>
    </details>) : <p role="status">No verified download files are available for this model.</p>}
  </section>;
}

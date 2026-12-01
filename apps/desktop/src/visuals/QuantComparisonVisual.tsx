import { useMemo, useState, type CSSProperties } from "react";
import { fmtGb } from "../lib/format";

type QuantRow = { id: string; label: string; sizeBytes: number; quality: number; speed: number };

export function QuantComparisonVisual({ rows }: { rows: QuantRow[] }) {
  const [hover, setHover] = useState<QuantRow | null>(null);
  const maxSize = useMemo(() => Math.max(...rows.map(r => r.sizeBytes), 1), [rows]);
  const maxSpeed = useMemo(() => Math.max(...rows.map(r => r.speed), 1), [rows]);

  return (
    <section className="hb-visual hb-quant-chart" aria-labelledby="hb-quant-title">
      <header className="hb-visual-header">
        <h3 id="hb-quant-title">Quantization comparison</h3>
        <p className="hb-visual-sub">Size vs expected quality vs relative speed. Hover or focus a bar for details.</p>
      </header>
      {hover ? (
        <p className="hb-quant-readout" role="status">
          <strong>{hover.label}</strong> · {fmtGb(hover.sizeBytes)} · quality {hover.quality}/10 · speed {hover.speed}/10
        </p>
      ) : (
        <p className="hb-quant-readout hb-visual-sub" aria-hidden="true">Hover a bar for readouts</p>
      )}
      <div className="hb-quant-bars">
        {rows.map(row => (
          <button
            key={row.id}
            type="button"
            className="hb-quant-bar"
            style={{ "--size": `${(row.sizeBytes / maxSize) * 100}%`, "--quality": row.quality, "--speed": row.speed / maxSpeed } as CSSProperties}
            onMouseEnter={() => setHover(row)}
            onFocus={() => setHover(row)}
            onMouseLeave={() => setHover(null)}
            onBlur={() => setHover(null)}
            aria-label={`${row.label}, ${fmtGb(row.sizeBytes)}, quality ${row.quality}, speed ${row.speed}`}
          >
            <span className="hb-quant-bar-fill" />
            <span className="hb-quant-bar-label">{row.label}</span>
          </button>
        ))}
      </div>
      <div className="hb-visual-stats" aria-label="Summary">
        <span>Files: {rows.length}</span>
        <span>Smallest: {fmtGb(Math.min(...rows.map(r => r.sizeBytes)))}</span>
        <span>Fastest score: {Math.max(...rows.map(r => r.speed))}/10</span>
      </div>
    </section>
  );
}

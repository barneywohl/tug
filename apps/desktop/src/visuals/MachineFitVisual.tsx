import { useMemo, useState } from "react";
import { fmtGb } from "../lib/format";
import { fitForFile, type MoeHints } from "./memory-estimate";

type FileRow = {
  label: string;
  sizeBytes: number;
  vramBytes?: number | null;
  mixtureOfExperts?: boolean;
  activeRuntimeBytes?: number;
  totalWeightBytes?: number;
  streamSpeedMeasured?: string;
};

function moeHints(file: FileRow): MoeHints | undefined {
  if (!file.mixtureOfExperts) return undefined;
  return {
    mixtureOfExperts: true,
    activeRuntimeBytes: file.activeRuntimeBytes,
    totalWeightBytes: file.totalWeightBytes,
    streamSpeedMeasured: file.streamSpeedMeasured,
  };
}

export function MachineFitVisual({ machineBytes, vramBytes, files, contextMax = 32768 }: {
  machineBytes: number;
  vramBytes?: number | null;
  files: FileRow[];
  contextMax?: number;
}) {
  const [context, setContext] = useState(4096);
  const rows = useMemo(() => files.map(file => {
    const ram = fitForFile({ sizeBytes: file.sizeBytes, moe: moeHints(file) }, context, machineBytes);
    const vramNeed = file.vramBytes ?? Math.ceil((ram.totalWeightBytes ?? file.sizeBytes) * 1.15);
    const vramFit = vramBytes ? (vramNeed <= vramBytes ? "fits" : "tooBig") : "unknown";
    return { ...file, ram, vramNeed, vramFit };
  }), [files, context, machineBytes, vramBytes]);

  return (
    <section className="hb-visual hb-machine-fit" aria-labelledby="hb-fit-title">
      <header className="hb-visual-header">
        <h3 id="hb-fit-title">Will it run on this machine?</h3>
        <p className="hb-visual-sub">RAM and VRAM estimates for each quantization at your chosen context length.</p>
      </header>
      <label className="hb-visual-slider-label">
        Context length
        <input
          type="range"
          min={2048}
          max={contextMax}
          step={512}
          value={context}
          onChange={event => setContext(Number(event.target.value))}
          aria-valuetext={`${context} tokens`}
        />
        <span className="hb-visual-slider-value">{context.toLocaleString()} tokens</span>
      </label>
      <ul className="hb-fit-rows">
        {rows.map(row => (
          <li key={row.label}>
            <div className="hb-fit-row-head">
              <strong>{row.label}</strong>
              <span>
                {row.ram.totalWeightBytes && row.ram.totalWeightBytes > row.sizeBytes * 0.99
                  ? `${fmtGb(row.ram.totalWeightBytes)} total weights`
                  : fmtGb(row.sizeBytes)}
                {row.mixtureOfExperts ? " · MoE" : ""}
              </span>
            </div>
            <div className="hb-fit-gauges">
              <RamFitGauge ram={row.ram} cap={machineBytes} />
              <FitGauge label="VRAM" fit={row.vramFit} need={row.vramNeed} cap={vramBytes ?? null} />
            </div>
          </li>
        ))}
      </ul>
    </section>
  );
}

function RamFitGauge({ ram, cap }: { ram: ReturnType<typeof fitForFile>; cap: number }) {
  if (ram.kind === "ssdStream") {
    const pct = ram.residentBytes && cap ? Math.min(100, Math.round((ram.residentBytes / (cap * 0.6)) * 100)) : null;
    return (
      <div className="hb-fit-gauge is-ssd-stream">
        <div className="hb-fit-gauge-label">
          <span>RAM</span>
          <span>{ram.residentBytes && cap ? `${fmtGb(ram.residentBytes)} active · ${fmtGb(ram.totalWeightBytes ?? 0)} total` : "Estimate"}</span>
        </div>
        <p className="hb-fit-stream-outcome" role="status">
          <strong>May run with SSD expert streaming (slower; not measured here)</strong>
          <span className="hb-fit-stream-note">
            Full weights do not fit in memory; active experts plus shared weights may, with experts streamed from storage.
            {ram.streamSpeedMeasured
              ? ` Measured on this device: ${ram.streamSpeedMeasured}.`
              : " Throughput is not estimated here."}
          </span>
        </p>
        <div className="hb-fit-gauge-track" role="meter" aria-valuemin={0} aria-valuemax={100} aria-valuenow={pct ?? undefined} aria-label="Active MoE RAM footprint">
          <div className="hb-fit-gauge-fill" style={{ width: pct != null ? `${pct}%` : "0%" }} />
        </div>
      </div>
    );
  }
  return <FitGauge label="RAM" fit={ram.kind} need={ram.needsBytes} cap={cap} />;
}

function FitGauge({ label, fit, need, cap }: { label: string; fit: string; need: number | null; cap: number | null }) {
  const pct = need && cap ? Math.min(100, Math.round((need / (cap * 0.6)) * 100)) : null;
  const tone = fit === "fits" ? "is-ok" : fit === "tight" ? "is-tight" : fit === "tooBig" ? "is-bad" : "is-unknown";
  const outcome = fit === "fits" ? "Fits in memory" : fit === "tight" ? "Tight fit" : fit === "tooBig" ? "Does not fit" : "Unknown fit";
  return (
    <div className={`hb-fit-gauge ${tone}`}>
      <div className="hb-fit-gauge-label">
        <span>{label}</span>
        <span>{need && cap ? `${fmtGb(need)} / ${fmtGb(cap)}` : cap ? "Unknown" : "No GPU reported"}</span>
      </div>
      <p className="hb-visual-sub hb-fit-outcome-label">{outcome}</p>
      <div className="hb-fit-gauge-track" role="meter" aria-valuemin={0} aria-valuemax={100} aria-valuenow={pct ?? undefined} aria-label={`${label} fit`}>
        <div className="hb-fit-gauge-fill" style={{ width: pct != null ? `${pct}%` : "0%" }} />
      </div>
    </div>
  );
}

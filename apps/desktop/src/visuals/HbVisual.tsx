import { useState } from "react";
import { MachineFitVisual } from "./MachineFitVisual";
import { QuantComparisonVisual } from "./QuantComparisonVisual";
import { DownloadTimelineVisual } from "./DownloadTimelineVisual";
import { TeamPlanVisual } from "./TeamPlanVisual";

type Payload = { type?: string; [key: string]: unknown };

function isRecord(value: unknown): value is Payload {
  return !!value && typeof value === "object" && !Array.isArray(value);
}

export function HbVisual({ payload, raw }: { payload: unknown; raw: string }) {
  const [sourceChoice, setSourceChoice] = useState<string | null>(null);
  const codeView = sourceChoice === raw;
  const source = <><button type="button" onClick={() => setSourceChoice(codeView ? null : raw)}>{codeView ? "Preview" : "Code"}</button>{codeView && <pre aria-label="Source code"><code>{raw}</code></pre>}</>;
  if (!isRecord(payload) || typeof payload.type !== "string") {
    return (
      <div className="hb-visual hb-visual-fallback">
        <p className="hb-visual-fallback-note" role="alert">Unrecognized Hugging Bay visual block.</p>
        {source}
      </div>
    );
  }
  switch (payload.type) {
    case "machine-fit":
      return <MachineFitVisual machineBytes={Number(payload.machineBytes) || 0} vramBytes={payload.vramBytes == null ? null : Number(payload.vramBytes)} files={Array.isArray(payload.files) ? payload.files as { label: string; sizeBytes: number; vramBytes?: number }[] : []} contextMax={Number(payload.contextMax) || 32768} />;
    case "quant-comparison":
      return <QuantComparisonVisual rows={Array.isArray(payload.rows) ? payload.rows as { id: string; label: string; sizeBytes: number; quality: number; speed: number }[] : []} />;
    case "download-timeline":
      return <DownloadTimelineVisual steps={Array.isArray(payload.steps) ? payload.steps as import("./DownloadTimelineVisual").TimelineStep[] : []} live={payload.live === true} />;
    case "team-plan":
      return <TeamPlanVisual title={typeof payload.title === "string" ? payload.title : undefined} steps={Array.isArray(payload.steps) ? payload.steps as { id: string; title: string; model?: string; effort?: string; status: "pending" | "working" | "waiting" | "done" | "blocked" }[] : []} />;
    default:
      return (
        <div className="hb-visual hb-visual-fallback">
          <p className="hb-visual-fallback-note" role="alert">Unknown visual type “{payload.type}”.</p>
          {source}
        </div>
      );
  }
}

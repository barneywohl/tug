import type { DlState } from "../lib/bridge";

export type TimelineStep = { id: string; label: string; state: DlState | "pending"; at?: string; detail?: string };

const ORDER: (DlState | "pending")[] = [
  "queued", "connecting", "getting", "checking", "ready",
];

export function DownloadTimelineVisual({ steps, live = false }: { steps: TimelineStep[]; live?: boolean }) {
  const index = new Map(ORDER.map((s, i) => [s, i]));
  const sorted = [...steps].sort((a, b) => (index.get(a.state) ?? 99) - (index.get(b.state) ?? 99));

  return (
    <section className="hb-visual hb-download-timeline" aria-labelledby="hb-dl-title">
      <header className="hb-visual-header">
        <h3 id="hb-dl-title">Download and verify</h3>
        <p className="hb-visual-sub">{live ? "Live progress from this device." : "Recorded steps for this file."}</p>
      </header>
      <ol className="hb-timeline">
        {sorted.map(step => {
          const active = step.state !== "pending" && step.state !== "ready";
          const done = step.state === "ready" || ORDER.indexOf(step.state as DlState) < ORDER.indexOf("ready");
          return (
            <li key={step.id} className={done ? "is-done" : active ? "is-active" : ""}>
              <span className="hb-timeline-dot" aria-hidden="true" />
              <div>
                <strong>{step.label}</strong>
                {step.detail ? <p className="hb-visual-sub">{step.detail}</p> : null}
                {step.at ? <time dateTime={step.at}>{step.at}</time> : null}
              </div>
            </li>
          );
        })}
      </ol>
    </section>
  );
}

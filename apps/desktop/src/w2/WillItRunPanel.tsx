import { useEffect, useState } from "react";
import { EXPERT_STREAMING } from "../lib/convergence";
import { fetchRunPlan, streamsWarning, tierHeadline, tokBand, type RunPlanUi } from "../lib/run-plan";

/** "Will it run on this machine?" — native GGUF planner tier + one-line reason. */
export function WillItRunPanel({
  modelKey,
  path,
  fileSizeBytes,
  enabled = true,
}: {
  modelKey: string;
  path: string | null;
  fileSizeBytes: number | null;
  enabled?: boolean;
}) {
  const [plan, setPlan] = useState<RunPlanUi | null>(null);
  const [loading, setLoading] = useState(false);

  useEffect(() => {
    if (!EXPERT_STREAMING || !enabled || !path || !fileSizeBytes) {
      setPlan(null);
      return;
    }
    let alive = true;
    setLoading(true);
    void fetchRunPlan({ path, fileSizeBytes }).then((p) => {
      if (alive) {
        setPlan(p);
        setLoading(false);
      }
    });
    return () => {
      alive = false;
    };
  }, [modelKey, path, fileSizeBytes, enabled]);

  if (!EXPERT_STREAMING || !enabled || !path || !fileSizeBytes) return null;

  return (
    <section className="will-it-run-panel" data-tier={plan?.fit.class ?? "pending"} aria-label="Will it run on this machine?">
      <h3>Will it run on this machine?</h3>
      {loading ? <p className="quiet">Checking this model against your computer…</p> : null}
      {!loading && plan ? (
        <>
          <p className="will-it-run-line" data-testid="will-it-run-reason">{tierHeadline(plan)}</p>
          {tokBand(plan) ? <p className="quiet" data-testid="will-it-run-tok">{tokBand(plan)}</p> : null}
          {streamsWarning(plan) ? (
            <p className="quiet" data-testid="will-it-run-ssd">
              First reply and long prompts take a while. Heavy SSD reads while chatting; keep this model on fast storage.
            </p>
          ) : null}
        </>
      ) : null}
    </section>
  );
}

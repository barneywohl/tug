import { useCallback, useEffect, useState } from "react";
import { fetchHardwareChatRecommendation, type HardwareRecommendationView } from "../lib/hardware-recommendation";
import { formatAlternativeLine } from "../../shared-catalog/lib/desktop-machine-recommendation.mjs";
import { FeatureHint } from "./FeatureHint";

export function HardwareRecommendationCard({ enabled }: { enabled: boolean }) {
  const [view, setView] = useState<HardwareRecommendationView | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [loading, setLoading] = useState(false);

  const refresh = useCallback(() => {
    if (!enabled) {
      setView(null);
      setError(null);
      return;
    }
    setLoading(true);
    setError(null);
    void fetchHardwareChatRecommendation()
      .then((v) => {
        setView(v);
        if (!v.headline) setError("No chat model recommendation is available for this machine right now.");
      })
      .catch((e) => setError(e instanceof Error ? e.message : String(e)))
      .finally(() => setLoading(false));
  }, [enabled]);

  useEffect(() => {
    refresh();
  }, [refresh]);

  if (!enabled) return null;

  return (
    <section className="pcard" aria-label="Hardware recommendation" data-testid="hardware-recommendation">
      <h2>Model for this computer</h2>
      <FeatureHint id="hardware-pick-0274">New: this pick asks Hugging Bay using only this computer’s memory size, chip family and operating system. You can turn it off in Settings › Labs.</FeatureHint>
      {loading ? <p role="status">Checking this computer and the catalog…</p> : null}
      {error ? <p role="status">{error}</p> : null}
      {view?.headline ? <p className="body" data-testid="hardware-recommendation-headline">{view.headline}</p> : null}
      {view?.why ? <p className="quiet" data-testid="hardware-recommendation-why">{view.why}</p> : null}
      {view?.alternatives?.length ? (
        <details className="expert">
          <summary>More</summary>
          <ul className="quiet">
            {view.alternatives.map((alt) => (
              <li key={String(alt.artifactId || alt.repo)}>{formatAlternativeLine(alt)}</li>
            ))}
          </ul>
        </details>
      ) : null}
      <button type="button" className="btn-quiet sm" disabled={loading} onClick={refresh}>
        Check again
      </button>
    </section>
  );
}

/**
 * The one-question outcome, shown where the user is now looking around
 * (Discover): W1-ONEQ-PREP for a download-ready pick (the real job's measured
 * percentage — the row disappears when the job leaves `getting`), or
 * W1-ONEQ-WITHHELD + quiet `Tell me when it’s checked →` (→ the parked card)
 * for a withheld one. WQ-5b sits under it as the universal quiet line.
 */
import { useEffect, useState } from "react";
import { W1 } from "../lib/strings";
import { api, modelIdentity, type Job } from "../lib/bridge";
import { NotifyDoor } from "../w2/NotifyCard";
import { pctOf, type PrepOutcome } from "./prep";
import { describePrepFailure } from "../lib/download-gates";

export function PrepStatus({ outcome, weakLine, onChat }: { outcome: PrepOutcome; weakLine?: string | null; onChat?: (modelId: string) => void }) {
  const [currentJob, setJob] = useState<Job | null>(outcome.kind === "started" ? outcome.job : null);
  const job = outcome.kind === "started" && currentJob?.id === outcome.job.id ? currentJob : null;
  const [notify, setNotify] = useState(false);
  useEffect(() => {
    if (outcome.kind !== "started") return;
    let alive = true;
    let revision = 0;
    let un: (() => void) | undefined;
    setJob(outcome.job);
    // Subscribe before reading: a quick download may finish before this mounts.
    void api.downloads.onJob((j) => {
      if (alive && j.id === outcome.job.id) { ++revision; setJob(j); }
    }).then(async (u) => {
      if (!alive) { u(); return; }
      un = u;
      const atRead = revision;
      const jobs = await api.downloads.list();
      const current = jobs.find((j) => j.id === outcome.job.id);
      if (alive && revision === atRead && current) setJob(current);
    }).catch(() => { /* Live events and the initial job remain available. */ });
    return () => { alive = false; un?.(); };
  }, [outcome]);

  if (outcome.kind === "failed") {
    const failure = describePrepFailure(outcome.error, outcome.reasonCodes);
    return <p role="status">{failure.what} {failure.next}</p>;
  }
  if (outcome.kind === "none" || outcome.kind === "noRoom") return <p role="status">{outcome.kind === "none" ? "No model found for this choice." : "There isn’t enough room for this download."}</p>;

  const pct = pctOf(job);
  const readyModelId = job?.state === "ready" && job.check?.verdict === "matched" ? job.libraryModelId : null;
  return (
    <div className="prep-status" role="status" aria-live="polite">
      {outcome.kind === "withheld" ? (
        <>
          <p className="prep-line">{W1.ONEQ_WITHHELD(modelIdentity(outcome.program))}</p>
          <NotifyDoor label={W1.ONEQ_NOTIFY} open={notify} onToggle={setNotify} />
        </>
      ) : job && ["getting", "connecting", "queued", "checking"].includes(job.state) ? (
        <>
          <p className="prep-line">{W1.ONEQ_PREP(modelIdentity(outcome.program), pct ?? 0)}</p>
          <div className="bar thin" aria-hidden="true">
            <div style={{ width: `${pct ?? 0}%` }} />
          </div>
        </>
      ) : null}
      {job && !["getting", "connecting", "queued", "checking"].includes(job.state) ? <p className="prep-line">{job.state === "ready" ? "Your model is in the Library." : job.state === "paused" ? "The download is paused." : "The download stopped. Open Downloads to continue."}</p> : null}
      {readyModelId && onChat ? <button className="btn" onClick={() => onChat(readyModelId)}>Start chatting</button> : null}
      {weakLine ? <p className="quiet">{weakLine}</p> : null}
      {job?.state !== "ready" ? <p className="quiet">{W1.WQ_5B}</p> : null}
    </div>
  );
}

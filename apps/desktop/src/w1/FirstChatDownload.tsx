import { invitationEnabled } from "../immersive/phase-flags";
import { useEffect, useRef, useState } from 'react';
import { RetryButton } from "../components/RetryButton";
import { api, type Job } from '../lib/bridge';
import { fmtEta, fmtGb } from '../lib/format';
import { pctOf, type PrepOutcome } from './prep';
import { describePrepFailure } from '../lib/download-gates';
import { downloadRetryNote, downloadServiceHold, plainDownloadError } from '../lib/downloadErrors';

/** Snapshot after subscribing closes the fast-download/event-before-mount race. */
export function FirstChatDownload({ outcome, onReady, onRetry, alternative = null, purpose }: {
  purpose?: "build";
  outcome: PrepOutcome; onReady?: (modelId: string) => void; onRetry?: () => Promise<unknown> | void;
  /** A different model that IS ready to download right now. */
  alternative?: { label: string; onPick: () => void } | null;
}) {
  const [job, setJob] = useState<Job | null>(outcome.kind === 'started' ? outcome.job : null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState(false);
  const delivered = useRef<string | null>(null);
  useEffect(() => {
    setJob(outcome.kind === 'started' ? outcome.job : null);
    if (outcome.kind !== 'started') return;
    let alive = true;
    let unlisten = () => {};
    let revision = 0;
    let request = 0;
    const snapshot = async () => {
      const at = revision;
      const ticket = ++request;
      try {
        const jobs = await api.downloads.list();
        const current = jobs.find(j => j.id === outcome.job.id);
        if (alive && at === revision && ticket === request && current) setJob(current);
      } catch { /* Keep the last measured state; poll again. */ }
    };
    void api.downloads.onJob(j => {
      if (alive && j.id === outcome.job.id) { ++revision; setJob(j); }
    }).then(un => { if (!alive) un(); else { unlisten = un; void snapshot(); } }).catch(() => { void snapshot(); });
    const timer = window.setInterval(() => { void snapshot(); }, 1500);
    return () => { alive = false; unlisten(); window.clearInterval(timer); };
  }, [outcome]);
  useEffect(() => {
    if (job?.state === 'ready' && job.check?.verdict === 'matched' && job.libraryModelId && delivered.current !== job.id && onReady) {
      delivered.current = job.id;
      onReady(job.libraryModelId);
    }
  }, [job, onReady]);

  const retry = async () => {
    if (!job || busy) return;
    setBusy(true); setError(false);
    try {
      const next = ['checkFailed', 'ready'].includes(job.state) ? await api.downloads.recheck(job.id)
        : ['mismatch', 'partialVanished', 'hashResume'].includes(job.state) ? await api.downloads.restartFresh(job.id)
        : await api.downloads.resume(job.id);
      if (next) setJob(next); else setError(true);
    } catch { setError(true); }
    finally { setBusy(false); }
  };
  if (outcome.kind !== 'started') {
    const failure = outcome.kind === 'failed' ? describePrepFailure(outcome.error, outcome.reasonCodes) : null;
    return <div role="status">
      <p>{failure ? failure.what
        : outcome.kind === 'noRoom' ? 'There isn’t enough room. Free some space, then try again.'
        : outcome.kind === 'withheld' ? 'This chat file isn’t ready to download from Hugging Bay yet.' : 'No chat model found.'}</p>
      {failure ? <p className="quiet" data-testid="prep-next-step">{failure.next}</p> : null}
      {alternative ? <button className="btn" onClick={alternative.onPick}>{`Try ${alternative.label} instead`}</button> : null}
      {onRetry && (!failure || failure.retry || outcome.kind === 'noRoom') ? <RetryButton className={alternative ? 'btn-quiet' : 'btn'} onRetry={onRetry} /> : null}
    </div>;
  }
  const pct = pctOf(job);
  const immersive = invitationEnabled() && purpose === "build";
  const active = job && ['queued', 'connecting', 'getting', 'checking', 'interrupted'].includes(job.state);
  const hold = job?.state === 'failed' ? downloadServiceHold(job.failReason) : null;
  const restart = ['mismatch', 'partialVanished', 'hashResume'].includes(job?.state ?? '');
  return <div className="prep-status" aria-live="polite">
    {active ? <>
      <p role="status">{downloadRetryNote(job.failReason) || (job.state === 'checking' ? 'Checking the downloaded file…' : job.state === 'interrupted' ? 'Restoring the interrupted download…' : job.state === 'getting' ? `Downloading${immersive || pct === null ? '' : ` · ${pct}%`}` : 'Connecting to the download…')}</p>
      {immersive ? job.bytesTotal && job.state !== 'checking' ? <progress aria-label="Model download" max={job.bytesTotal} value={job.bytesDone}/> : null
        : <progress aria-label="Model download" style={{ width: '100%', maxWidth: '24rem' }} max={100} value={job.state === 'checking' ? Math.max(0, Math.min(100, job.checkProgress * 100)) : pct ?? undefined} />}
      <p>{fmtGb(job.bytesDone)}{job.bytesTotal ? ` of ${fmtGb(job.bytesTotal)}` : ''}{immersive ? job.state === 'getting' && Number.isFinite(job.speedBps) && job.speedBps > 0
        ? ` · ${(job.speedBps / 1_000_000).toLocaleString(undefined, { maximumFractionDigits: 2 })} MB/s` : ''
        : job.state === 'getting' && !job.etaWithheld && job.etaSeconds != null && Number.isFinite(job.etaSeconds) && job.etaSeconds > 0 ? ` · About ${fmtEta(job.etaSeconds)} left` : job.state === 'getting' ? ' · Estimating time left…' : ''}</p>
      <p className="quiet">{purpose === "build" ? "Start the build when the model is ready." : "Chat opens when the file is ready."}</p>
    </> : job?.state === 'ready' ? job.check?.verdict === 'matched' && job.libraryModelId ? <p role="status">{purpose === "build" ? "The model is ready." : "Opening your chat…"}</p> : <>
      <p role="status">The file is not ready for chat. Check it again.</p>
      <button className="btn" disabled={busy} onClick={() => { void retry(); }}>Check file again</button>
    </> : <>
      <p role="status">{job?.state === 'paused' ? 'Download paused. Resume when you’re ready.'
        : job?.state === 'cancelled' ? 'Download cancelled.'
        : job?.state === 'partialVanished' ? 'The saved part of this download is missing. Start the download again.'
        : job?.state === 'hashResume' ? 'The saved part could not be reused. Download the file again.'
        : job?.state === 'interrupted' ? 'The download was interrupted. Resume when you’re ready.'
        : job?.state === 'offline' ? 'You’re offline. Reconnect, then resume the download.'
        : job?.state === 'diskFull' ? 'Free some disk space, then try again.'
        : job?.state === 'mismatch' ? 'The file check did not match. Download it again.'
        : hold?.what ?? plainDownloadError(job?.failReason) ?? 'The download stopped. Try again or choose another model.'}</p>
      {hold ? <p className="quiet">{hold.next}</p> : null}
      <button className="btn" disabled={busy} onClick={() => { void retry(); }}>{busy ? 'Trying again…' : restart ? 'Download again' : ['paused', 'cancelled', 'interrupted', 'offline'].includes(job?.state ?? '') ? 'Resume download' : 'Try again'}</button>
    </>}
    {active && job.state !== "checking" ? <div className="model-actions">
      <button className="btn-quiet" disabled={busy} onClick={() => { setBusy(true); void api.downloads.pause(job.id).catch(() => setError(true)).finally(() => setBusy(false)); }}>Pause</button>
      <button className="btn-quiet" disabled={busy} onClick={() => { setBusy(true); void api.downloads.cancel(job.id).catch(() => setError(true)).finally(() => setBusy(false)); }}>Cancel download</button>
    </div> : null}
    {error ? <p role="alert">Couldn’t restart the download. Try again.</p> : null}
  </div>;
}

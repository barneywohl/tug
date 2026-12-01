/**
 * F4 · The download rail — one surface, three phases (Getting → Checking →
 * Ready), one morphing hero line per state, one primary action per state.
 * Frames: w2_f4_s0_newversion, s2, s6, s8, s10, s13, s15, s16, s17 (cb7), s18,
 * offline_mid, ca6, ca7, ca8, ca9, ca11, ca5a, cb5, cb8, cc11, W4 interrupted.
 *
 * Every number here is measured (bytes on disk, measured speed, an ETA that is
 * earned after 15 s and withdrawn on a dip). `✓ Checked` renders ONLY when
 * `job.check.verdict === "matched"`. `nothing is lost` / `saved and safe`
 * render only when the partial bytes are on disk AND the server honored Range.
 */
import { useState } from "react";
import { W2, W5 } from "../lib/locks-w2w5";
import { notifyDownloadDeleted } from "../lib/download-events";
import { W4 } from "../lib/locks-w3w4";
import { api, type Diagnosis, type Job } from "../lib/bridge";
import { fmtEta, fmtGb } from "../lib/format";
import { applyMachineSlot } from "../lib/strings";
import { FileLabels } from "../lib/LabelLines";
import { downloadRetryNote, downloadServiceHold, plainDownloadError } from "../lib/downloadErrors";

function phaseOf(state: Job["state"]): 0 | 1 | 2 {
  if (state === "checking" || state === "mismatch" || state === "checkFailed") return 1;
  if (state === "ready") return 2;
  return 0;
}

export function Rail({
  job,
  os,
  onOpenLibrary,
  onStartChatting,
  onDeleted,
  onFreeUp,
}: {
  job: Job;
  os: string;
  onOpenLibrary: () => void;
  onStartChatting: (modelId: string) => void;
  onDeleted: () => void;
  onFreeUp?: () => void;
}) {
  const slot = (t: string) => applyMachineSlot(t, os);
  const [diag, setDiag] = useState<Diagnosis | null>(null);
  const [means, setMeans] = useState(false);
  const [deleteError, setDeleteError] = useState(false);
  const [deleting, setDeleting] = useState(false);
  const phase = phaseOf(job.state);
  const total = job.bytesTotal ? fmtGb(job.bytesTotal) : "";
  const done = fmtGb(job.bytesDone);
  const pct = job.bytesTotal ? Math.floor((job.bytesDone / job.bytesTotal) * 100) : 0;
  const saved = job.bytesVerifiedOnDisk && job.bytesDone > 0;
  const safeToClaim = saved && job.resumable; // honesty guard (§4.7)
  const hold = job.state === 'failed' ? downloadServiceHold(job.failReason) : null;
  // A download produces one exact Library row. A lone safetensors file does
  // not establish a complete installed MLX runtime or model snapshot.
  const chatModelId = job.check?.verdict === "matched" && /\.gguf$/i.test(job.fileName) ? job.libraryModelId : null;

  const d = api.downloads;
  const diagnose = async () => setDiag(await d.diagnose(job.id));
  const remove = async () => {
    if (deleting) return;
    setDeleting(true); setDeleteError(false);
    try { if (await d.delete(job.id)) { notifyDownloadDeleted(job.id); onDeleted(); } else setDeleteError(true); }
    catch { setDeleteError(true); }
    finally { setDeleting(false); }
  };

  const bar = (determinate: boolean) => (
    <div className={determinate ? "bar" : "bar indeterminate"} role="progressbar" aria-label="Download progress" aria-valuemin={0} aria-valuemax={100} aria-valuenow={determinate ? pct : undefined}>
      <div style={determinate ? { width: `${pct}%` } : undefined} />
    </div>
  );

  const diagBlock = diag ? (
    <div className="panel">
      <p style={{ margin: "0 0 4px" }}>{diag.serverReachable ? W2.DIAG_REACHABLE : W2.DIAG_UNREACHABLE}</p>
      <p style={{ margin: "0 0 4px" }}>{slot(W2.DIAG_ROOM(fmtGb(diag.freeBytes), fmtGb(diag.remainingBytes)))}</p>
      <p style={{ margin: 0 }}>{diag.partialOnDisk ? W2.DIAG_PARTIAL : W2.DIAG_NOPARTIAL}</p>
    </div>
  ) : null;

  let body: JSX.Element;
  switch (job.state) {
    // W4 L9 import: no rail phases were ever real for this file; the W4 grammar renders.
    case "unwatched":
      body = (
        <>
          <p className="meta">{W4.UNWATCHED_Q}</p>
          <p className="hero-line">{W4.UNWATCHED_B}</p>
          <div className="actions">
            <button className="btn" onClick={() => api.downloads.checkUnwatched(job.id)}>
              {W4.UNWATCHED_ACTION}
            </button>
          </div>
        </>
      );
      break;
    case "checkUnavailable":
      body = (
        <>
          <p className="meta">{W4.UNWATCHED_Q}</p>
          <p className="hero-line">{W4.UNWATCHED_NO_FP}</p>
        </>
      );
      break;
    case "queued":
      body = (
        <>
          <p className="hero-line">{W2.QUEUED}</p>
          {job.queuedBehind ? <p className="sub">{W2.QUEUED_SUB(job.queuedBehind, job.name)}</p> : null}
          <div className="actions">
            <button className="btn-quiet" onClick={() => d.cancel(job.id)}>
              {W2.CANCEL_DL}
            </button>
          </div>
        </>
      );
      break;
    case "connecting":
      body = (
        <>
          <p className="hero-line">{W2.CONNECTING}</p>
          {bar(false)}
          <p className="sub" role="status">{downloadRetryNote(job.failReason) || W2.CONNECTING_SUB}</p>
          <div className="actions">
            <button className="btn-quiet" onClick={() => d.cancel(job.id)}>
              {W2.CANCEL}
            </button>
          </div>
        </>
      );
      break;
    case "interrupted":
      body = (
        <>
          <p className="hero-line">Restoring the interrupted download…</p>
          <p className="sub">Saved downloads will pause until you choose Resume.</p>
          {bar(!!job.bytesTotal)}
        </>
      );
      break;
    case "getting":
    case "stalled":
      body = (
        <>
          {job.state === "stalled" ? (
            <>
              <p className="hero-line">{W2.STALLED_HEAD}</p>
              {saved ? <p className="sub">{W2.STALLED_SUB(done, total)}</p> : null}
              {bar(!!job.bytesTotal)}
              <div className="actions">
                <button className="btn" onClick={diagnose}>
                  {W2.CHECK_WRONG}
                </button>
                <button className="btn-quiet" onClick={() => setDiag(null)}>
                  {W2.WAIT_SEE}
                </button>
              </div>
              {diagBlock}
            </>
          ) : (
            <>
              {job.resumedAtPct != null ? <p className="sub">{W2.S10(job.resumedAtPct, done, total)}</p> : null}
              {job.newVersion ? (
                <>
                  <p className="hero-line">{W2.S0NEW_HEAD}</p>
                  <p className="sub">{W2.S0NEW_SUB}</p>
                </>
              ) : null}
              <p className="hero-line">{job.bytesTotal ? W2.S2(pct, done, total) : W2.CONNECTING}</p>
              {job.handoff ? <p className="sub">{W2.HANDOFF_LINE}</p> : null}
              {job.etaSeconds != null ? <p className="sub">{W2.S2_ETA(fmtEta(job.etaSeconds))}</p> : job.etaWithheld ? <p className="quiet">{W2.S2_ETA_WITHDRAWN}</p> : null}
              {bar(!!job.bytesTotal)}
              {job.expectedSha256 ? <p className="sub">{W2.PROMISE}</p> : null}
              <p className="quiet">{W2.S2_BG}</p>
              <div className="actions">
                <button className="btn-quiet" onClick={() => d.pause(job.id)}>
                  {W2.PAUSE}
                </button>
                <button className="btn-quiet" onClick={() => d.cancel(job.id)}>
                  {W2.CANCEL_DL}
                </button>
              </div>
            </>
          )}
        </>
      );
      break;
    case "paused":
      body = (
        <>
          <p className="hero-line">{W2.S6(done, total)}</p>
          {bar(!!job.bytesTotal)}
          <div className="actions">
            <button className="btn" onClick={() => d.resume(job.id)}>
              {W2.RESUME}
            </button>
            <button className="btn-quiet" onClick={() => d.cancel(job.id)}>
              {W2.CANCEL_DL}
            </button>
          </div>
        </>
      );
      break;
    case "offline":
      body = (
        <>
          <p className="hero-line">{W2.OFFLINE_MID}</p>
          {saved ? <p className="sub">{W2.OFFLINE_SAVED(done, total)}</p> : null}
          <p className="quiet">{W2.OFFLINE_CONT}</p>
        </>
      );
      break;
    case "diskFull":
      body = (
        <>
          <p className="hero-line">{W2.S8_HEAD}</p>
          <p className="sub">{W2.S8_SUB(done, total)}</p>
          <button className="btn" onClick={onFreeUp ?? (() => { window.location.hash = "/app/settings/downloads"; })}>
            {W5.DISKFULL_BTN}
          </button>
        </>
      );
      break;
    case "cancelled":
      body = (
        <>
          <p className="hero-line">{saved ? W2.CANCELLED_HEAD(done, total) : "Download stopped."}</p>
          {saved ? <p className="sub">{W2.CANCELLED_SUB}</p> : null}
          <div className="actions">
            <button className="btn" onClick={() => d.resume(job.id)}>
              {W2.RESUME}
            </button>
            <button className="btn-quiet" disabled={deleting} onClick={() => void remove()}>
              {W2.DELETE_PARTIAL}
            </button>
          </div>
        </>
      );
      break;
    case "failed":
      body =
        job.strikes >= 3 ? (
          <>
            <p className="hero-line">{W2.STRIKE_HEAD(pct)}</p>
            {safeToClaim ? <p className="sub">{W2.STRIKE_SAFE(done, total)}</p> : null}
            <p className="sub">{hold?.next ?? W2.STRIKE_ADVICE}</p>
            {job.failReason ? <p className="quiet" style={{ overflowWrap: "anywhere" }}>{plainDownloadError(job.failReason)}</p> : null}
            <div className="actions">
              <button className="btn" onClick={() => d.resume(job.id)}>
                {W2.TRY_AGAIN}
              </button>
              <button className="btn-quiet" onClick={diagnose}>
                {W2.CHECK_WRONG}
              </button>
            </div>
            {diagBlock}
          </>
        ) : (
          <>
            <p className="hero-line">{W2.FAILED_HEAD}</p>
            <p className="sub">{safeToClaim ? W2.FAILED_SUB(pct, done, total) : saved ? W2.FAILED_SUB_NORESUME(pct) : W2.FAILED_SUB_NOBYTES}</p>
            {job.failReason ? <p className="quiet" style={{ overflowWrap: "anywhere" }}>{plainDownloadError(job.failReason)}</p> : null}
            {hold ? <p className="sub">{hold.next}</p> : null}
            <div className="actions">
              <button className="btn" onClick={() => d.resume(job.id)}>
                {W2.TRY_AGAIN}
              </button>
              <button className="btn-quiet" disabled={deleting} onClick={() => void remove()}>
                {W2.DELETE}
              </button>
            </div>
          </>
        );
      break;
    case "partialVanished":
      body = (
        <>
          <p className="hero-line">The saved part of this download is missing. Start the download again.</p>
          <button className="btn" onClick={() => d.restartFresh(job.id)}>
            {W2.S14_BTN}
          </button>
        </>
      );
      break;
    case "hashResume":
      body = (
        <>
          <p className="hero-line" role="alert">
            The saved part could not be reused. Choose Download again.
          </p>
          <p className="sub">{W2.HASHRESUME_SUB(fmtGb(job.clearedBytes ?? 0))}</p>
          <div className="actions">
            <button className="btn" onClick={() => d.restartFresh(job.id)}>
              {W2.HASHRESUME_BTN}
            </button>
            <button className="btn-quiet" disabled={deleting} onClick={() => void remove()}>
              {W2.HASHRESUME_DEL}
            </button>
          </div>
        </>
      );
      break;
    case "checking":
      body = (
        <>
          <p className="hero-line">{W2.S15}</p>
          <p className="sub">{W2.S15_SUB}</p>
          <div className="bar" role="progressbar" aria-label="File check progress" aria-valuemin={0} aria-valuemax={100} aria-valuenow={Math.round(job.checkProgress * 100)}>
            <div style={{ width: `${Math.round(job.checkProgress * 100)}%` }} />
          </div>
        </>
      );
      break;
    case "ready":
      body = (
        <>
          <p className="hero-line">{slot(W2.CHECKED)}</p>
          <p className="quiet">{W2.CHECKED_LIMIT}</p>
          <p className="quiet">
            <button className="inline-link" onClick={() => setMeans((v) => !v)}>
              {W2.S16_MEANS_Q}
            </button>
            {means ? <span> {W2.S16_MEANS_A}</span> : null}
          </p>
          {!chatModelId ? <p className="quiet">{/\.gguf$/i.test(job.fileName)
            ? "Open the Library to review this model before starting a chat."
            : "Chat is not supported for this downloaded file. Open the Library to manage it."}</p> : null}
          <div className="actions">
            {chatModelId ? <button className="btn" onClick={() => onStartChatting(chatModelId)}>
              {W2.START_CHATTING}
            </button> : null}
            <button className={chatModelId ? "btn-quiet" : "btn"} onClick={onOpenLibrary}>
              {W2.OPEN_IN_LIBRARY}
            </button>
            <button className="btn-quiet" onClick={() => api.revealDownloads()}>
              {os === "macos" ? "Show in Finder" : os === "windows" ? "Show in Explorer" : "Show in Files"}
            </button>
            <button className="btn-quiet" onClick={() => d.recheck(job.id)}>
              {W2.CHECK_AGAIN}
            </button>
          </div>
        </>
      );
      break;
    case "mismatch":
      body = (
        <>
          <p className="hero-line" role="alert">
            {W2.S17_HEAD}
          </p>
          <p className="sub">{W2.S17_CAUSE}</p>
          <button className="btn" onClick={() => d.restartFresh(job.id)}>
            {W2.S17_BTN}
          </button>
        </>
      );
      break;
    case "checkFailed":
      body = (
        <>
          <p className="hero-line">{W2.S18_HEAD}</p>
          <p className="sub">{W2.S18_SUB}</p>
          <button className="btn skeleton" disabled aria-disabled="true">
            {W2.S18_CHAT}
          </button>
          <p className="quiet">{W2.S18_OFF}</p>
          {job.expectedSha256 ? (
            <button className="btn-quiet" onClick={() => d.recheck(job.id)}>
              {W2.S18_RETRY}
            </button>
          ) : null}
        </>
      );
      break;
  }

  return (
    <div className="page">
      <div className="nm download-title" style={{ fontSize: 22, fontWeight: 700 }} title={job.name}>
        {job.name}
      </div>
      <p className="meta download-meta" title={job.fileName}>
        {job.fileName}
      </p>
      {/* LABELS (information only), on their own lines under the file line. */}
      {job.licenseLabel ? <FileLabels licenseLabel={job.licenseLabel} scanFlagged={job.scanFlagged} /> : null}
      <div className="rail" aria-label="Download progress">
        <div className={"phase " + (phase === 0 ? "now" : "done")}>{W2.RAIL_GETTING}</div>
        <div className={"phase " + (phase === 1 ? "now" : phase > 1 ? "done" : "")}>{W2.RAIL_CHECKING}</div>
        <div className={"phase " + (phase === 2 ? "now" : "")}>{W2.RAIL_READY}</div>
      </div>
      <div aria-live="polite">{body}</div>
      {deleteError ? <p role="alert">Couldn’t remove this download. Try again.</p> : null}
    </div>
  );
}

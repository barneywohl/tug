/**
 * W4 Downloads — the F4 rail rendered as a list (frames/dl_*_final + Cycle A/B
 * states). W2's rail and this list are ONE state machine (handoff §5.3): both
 * render the ONE download record (`bridge.Job`, written by the downloader in
 * `download.rs`, persisted in `downloads.json`). Every action here is the
 * real downloader command; a row's title opens the rail for that job.
 *
 * Honesty guards carried verbatim:
 * - `nothing was lost` only when `resumable` (server honours Range);
 * - the saved-bytes line only when `bytesVerifiedOnDisk`;
 * - `✓ Checked` only in the `ready` state (a real SHA-256 match), always with
 *   its limit line;
 * - ETA only when earned (`etaSeconds`), withdrawn line when `etaWithheld`;
 * - the indeterminate bar only while no byte count is measurable (connecting);
 * - `Check it` on an unwatched row asks the catalog for the fingerprint; with
 *   none the row moves to the honest "we don't have its fingerprint" state.
 * - Offline: the [DRAFT] line ships (founder call open; the [EXACT] alternative
 *   stays in the lock register, flagged in the report).
 * - States the list has no designed card for (S8 disk-full, S14, C-B5, S17,
 *   S18) render the rail's own state line and open the rail.
 */
import { useRef, useState } from 'react';
import { api, type Job } from "../lib/bridge";
import { formatBytes, formatEta } from "../lib/api";
import { W4 } from "../lib/locks-w3w4";
import { W5 } from "../lib/locks-w2w5";
import { notifyDownloadDeleted } from "../lib/download-events";
import { stateLine } from "../w2/DownloadsSurface";
import { applyMachineSlot } from "../lib/strings";
import { FileLabels } from "../lib/LabelLines";
import { downloadRetryNote, downloadServiceHold, plainDownloadError } from "../lib/downloadErrors";
import { nonChatModel } from "../lib/chat-model";
import { jobStatus } from "../lib/simple-app";
import { FocusedDialog } from "../a11y/FocusedDialog";
import { StatusLine } from "../simple/StatusLine";

export function Downloads({
  jobs,
  onOpen,
  onOpenLibrary,
  onBrowse,
  reviewTag,
  os = "macos",
}: {
  /** The live list (null while loading). */
  jobs: Job[] | null;
  /** `{machine}` slot for the ✓ line ("this Mac" → "this PC" on Windows). */
  os?: string;
  /** Open the F4 rail for one job (`#/app/downloads/{id}`). */
  onOpen: (id: string) => void;
  onOpenLibrary: () => void;
  onBrowse: () => void;
  reviewTag?: string;
}) {
  return (
    <div className="page">
      {reviewTag ? <div className="dev-tag">{reviewTag}</div> : null}
      <h1>{W4.DL_H}</h1>
      {jobs === null ? (
        <div className="skeleton" />
      ) : jobs.length === 0 ? (
        <>
          <p className="lede">{W4.DL_EMPTY}</p>
          <button className="btn" onClick={onBrowse}>
            {W4.DL_EMPTY_ACTION}
          </button>
        </>
      ) : (
        jobs
          .slice()
          .sort((a, b) => (b.updatedAt > a.updatedAt ? 1 : -1))
          .map((j) => <JobCard key={j.id} j={j} os={os} onOpen={() => onOpen(j.id)} onOpenLibrary={onOpenLibrary} />)
      )}
    </div>
  );
}

/** Jobs newest first; in simple mode the ones working or needing you come first. */
export function JobList({ jobs, os, onOpen, onOpenLibrary, simple = false }: { jobs: Job[]; os: string; onOpen: (id: string) => void; onOpenLibrary: () => void; simple?: boolean }) {
  const rank = (j: Job) => (simple ? ({ Working: 0, "Needs you": 1, "Couldn’t finish": 2, Waiting: 3 } as Record<string, number>)[jobStatus(j).word] ?? 4 : 0);
  return (
    <>
      {jobs
        .slice()
        .sort((a, b) => rank(a) - rank(b) || (b.updatedAt > a.updatedAt ? 1 : -1))
        .map((j) => (
          <JobCard key={j.id} j={j} os={os} simple={simple} onOpen={() => onOpen(j.id)} onOpenLibrary={onOpenLibrary} />
        ))}
    </>
  );
}

function Rail({ stage }: { stage: 0 | 1 | 2 | 3 }) {
  // stage: 0 = Getting active · 1 = Checking active · 2 = Ready active · 3 = all done
  return (
    <div className="rail" aria-hidden="true">
      {W4.RAIL.map((label, i) => (
        <span key={label} style={{ display: "contents" }}>
          {i > 0 ? <span className="arrow">→</span> : null}
          <span className={i < stage ? "done" : i === stage ? "active" : ""}>{label}</span>
        </span>
      ))}
    </div>
  );
}

function pct(j: Job): number {
  return j.bytesTotal && j.bytesTotal > 0 ? Math.floor((j.bytesDone / j.bytesTotal) * 100) : 0;
}

export function JobCard({ j, os, onOpen, onOpenLibrary, simple = false }: { j: Job; os: string; onOpen: () => void; onOpenLibrary: () => void; simple?: boolean }) {
  const [recovering, setRecovering] = useState(false);
  const [recoveryError, setRecoveryError] = useState(false);
  const [deleteError, setDeleteError] = useState(false);
  const [deleting, setDeleting] = useState(false);
  const [confirmDelete, setConfirmDelete] = useState(false);
  const inFlight = useRef(false);
  const done = formatBytes(j.bytesDone);
  const total = formatBytes(j.bytesTotal ?? 0);
  const p = pct(j);
  const dl = api.downloads;
  const recover = async (action: () => Promise<Job | null>) => {
    if (inFlight.current) return;
    inFlight.current = true; setRecovering(true); setRecoveryError(false);
    try { if (!await action()) setRecoveryError(true); }
    catch { setRecoveryError(true); }
    finally { inFlight.current = false; setRecovering(false); }
  };
  const remove = async () => {
    if (deleting) return;
    setConfirmDelete(false);
    setDeleting(true); setDeleteError(false);
    try { if (await dl.delete(j.id)) notifyDownloadDeleted(j.id); else setDeleteError(true); }
    catch { setDeleteError(true); }
    finally { setDeleting(false); }
  };
  const recovery = (label: string, action: () => Promise<Job | null>) => <>
    <button className="btn-sm" disabled={recovering} onClick={() => { void recover(action); }}>{recovering ? 'Trying again…' : label}</button>
    {recoveryError ? <p role="alert">Couldn’t continue this download. Try again or open its details.</p> : null}
  </>;
  const unsupported = nonChatModel({task: '', name: j.name, fileName: j.fileName});
  const title = (
    <h2 className="t">
      <button className="link" type="button" onClick={onOpen} title={j.name} style={{ font: "inherit" }}>
        <span className="download-name">{j.name}</span>
        <span className="chev" aria-hidden="true">
          ›
        </span>
      </button>
    </h2>
  );
  // LABELS (information only): shown for app downloads; an import carries none
  // (the app knows nothing about its licence) — never an invented "No license listed".
  const labels = j.licenseLabel ? <FileLabels licenseLabel={j.licenseLabel} scanFlagged={j.scanFlagged} /> : null;
  const titleBlock = (
    <>
      {title}
      {labels}
      {confirmDelete ? <><div className="sheet-backdrop" aria-hidden="true" onClick={() => setConfirmDelete(false)} /><FocusedDialog className="sheet" aria-label="Delete partial download" onClose={() => setConfirmDelete(false)} onKeyDown={event => { if (event.key === "Enter" || event.key === "a") event.preventDefault(); }}>
        <p>Delete {done} of downloaded data? You will need to download it again.</p>
        <div className="quiet-row"><button type="button" className="btn-sm" onClick={() => setConfirmDelete(false)}>Keep download</button><button type="button" className="link" onClick={() => void remove()}>Delete partial download</button></div>
      </FocusedDialog></> : null}
      {deleteError ? <p role="alert">Couldn’t remove this download. Try again.</p> : null}
      {simple ? <StatusLine status={jobStatus(j)} /> : null}
      {j.managed !== false && j.bytesVerifiedOnDisk && j.bytesDone > 0 && <p className="m">Disk used: {done}{j.bytesTotal ? ` of ${total}` : ''}.</p>}
      {j.managed !== false && ['paused', 'offline', 'failed', 'cancelled'].includes(j.state) && j.resumable && j.bytesVerifiedOnDisk && j.bytesDone > 0 && <p className="m">Saved bytes are kept. Continue to resume this download.</p>}
    </>
  );
  const del = (
    <button className="link" disabled={deleting} onClick={() => { if (j.state !== "ready" && j.managed !== false && j.bytesDone > 0) setConfirmDelete(true); else void remove(); }}>
      {j.state === "ready" ? "Remove download record" : W4.READY_DELETE}
    </button>
  );
  // Simple mode: no Getting → Checking → Ready rail; one shared status word instead.
  const card = simple ? "row-card job-simple" : "row-card";
  const rail = (stage: 0 | 1 | 2 | 3) => (simple ? null : <Rail stage={stage} />);
  const btn = (label: string, f: () => unknown, primary = false) => (
    <button className={primary ? "btn-sm" : "link"} onClick={() => void f()}>
      {label}
    </button>
  );

  switch (j.state) {
    case "connecting":
      return (
        <div className={card}>
          {titleBlock}
          {rail(0)}
          <p className="b">{W4.CA6_H}</p>
          <div className="progress indeterminate">
            <span />
          </div>
          <p className="m">{downloadRetryNote(j.failReason) || W4.CA6_B}</p>
          <div className="actions">{btn(W4.CA6_QUIET, () => dl.cancel(j.id))}</div>
        </div>
      );
    case "getting":
      return (
        <div className={card}>
          {titleBlock}
          {j.handoff ? <p className="m">{W4.CC11}</p> : null}
          {rail(0)}
          <p className="b">{W4.GETTING(p, done, total)}</p>
          <div className="progress">
            <span style={{ width: `${p}%` }} />
          </div>
          {j.etaWithheld ? (
            <p className="m">{W4.CA11_Q}</p>
          ) : j.etaSeconds != null && Number.isFinite(j.etaSeconds) && j.etaSeconds > 0 ? (
            <p className="m">{W4.GETTING_ETA(formatEta(j.etaSeconds))}</p>
          ) : <p className="m">Estimating time left...</p>}
          <p className="m">{W4.GETTING_Q}</p>
          <div className="actions">{btn(W4.GETTING_PAUSE, () => dl.pause(j.id))}{btn("Cancel", () => dl.cancel(j.id))}</div>
        </div>
      );
    case "checking":
      return (
        <div className={card}>
          {titleBlock}
          {rail(1)}
          <p className="b">{W4.CHECKING_A}</p>
          <p className="m">{W4.CHECKING_B}</p>
        </div>
      );
    case "ready":
      return (
        <div className={card}>
          {titleBlock}
          {rail(3)}
          {/* ✓ and its limit line are one announced block (no-stray-✓ lint). */}
          <div role="status">
            <p className="b ok">{applyMachineSlot(W4.READY_A, os)}</p>
            <p className="m">{W4.READY_B}</p>
            {unsupported ? <p className="m">{unsupported.limitation}</p> : !j.libraryModelId && !/\.gguf$/i.test(j.fileName) ? <p className="m">Chat is not supported for this downloaded file.</p> : null}
            <p className="m">Removing the download record leaves the file on disk.</p>
          </div>
          <div className="actions">
            {j.libraryModelId ? (
              <button className="btn-sm" onClick={onOpenLibrary}>
                {W4.READY_ACTION}
              </button>
            ) : null}
            {j.bytesVerifiedOnDisk && j.finalPath ? btn(os === "macos" ? W4.READY_REVEAL :
              os === "windows" ? "Show in Explorer" : "Show in Files", () => dl.revealPath(j.finalPath)) : null}
            {del}
          </div>
        </div>
      );
    case "paused":
      return (
        <div className={card}>
          {titleBlock}
          {rail(0)}
          <div className="progress">
            <span style={{ width: `${p}%` }} />
          </div>
          <p className="b">{W4.PAUSED}</p>
          <div className="actions">
            {recovery(W4.PAUSED_ACTION, () => dl.resume(j.id))}
            {del}
          </div>
        </div>
      );
    case "failed": {
      const hold = downloadServiceHold(j.failReason);
      if (hold) return <div className={card}>
        {titleBlock}{rail(0)}
        <p className="b">{hold.what}</p><p className="m">{hold.next}</p>
        {j.bytesVerifiedOnDisk ? <p className="m">{done} of {total} is on disk. The file will be checked before it is ready.</p> : null}
        <div className="actions">{recovery('Try again', () => dl.resume(j.id))}{btn('Download details', onOpen)}</div>
      </div>;
      const three = j.strikes >= 3;
      if (three) {
        return (
          <div className={card}>
            {titleBlock}
            {rail(0)}
            <p className="b">{W4.CA5A_A(p)}</p>
            {j.bytesVerifiedOnDisk ? <p className="b">{W4.CA5A_B(done, total)}</p> : null}
            <p className="m">{W4.CA5A_C}</p>
            <div className="actions">
              {recovery(W4.CA5A_ACTION, () => dl.resume(j.id))}
              {btn(W4.CA5A_QUIET, onOpen)}
            </div>
          </div>
        );
      }
      const reason = plainDownloadError(j.failReason) ?? W4.FAILED_REASON_UNKNOWN;
      return (
        <div className={card}>
          {titleBlock}
          {rail(0)}
          {j.resumable ? (
            <>
              <p className="b">{W4.FAILED_H}</p>
              <p className="m">{W4.FAILED_RESUMABLE(reason.replace(/[.]$/, ""))}</p>
            </>
          ) : (
            <>
              <p className="b">{W4.CA9_A}</p>
              <p className="m">{j.bytesVerifiedOnDisk ? W4.CA9_B(p, done, total) : reason}</p>
            </>
          )}
          <div className="actions">
            {recovery(W4.FAILED_ACTION, () => dl.resume(j.id))}
            {del}
          </div>
        </div>
      );
    }
    case "offline":
      return (
        <div className={card}>
          {titleBlock}
          {rail(0)}
          <div className="progress">
            <span style={{ width: `${p}%` }} />
          </div>
          <p className="b">{W4.OFFLINE_DRAFT}</p>
          <p className="m">{W4.OFFLINE_DRAFT_Q}</p>
          <div className="actions">{recovery('Resume download', () => dl.resume(j.id))}{del}</div>
        </div>
      );
    case "interrupted":
      return (
        <div className={card}>
          {titleBlock}
          {rail(0)}
          <p className="b">Restoring the interrupted download…</p>
          <p className="m">Saved downloads will pause until you choose Resume.</p>
        </div>
      );
    case "cancelled":
      return (
        <div className={card}>
          {titleBlock}
          {rail(0)}
          <p className="b">{j.bytesVerifiedOnDisk && j.bytesDone > 0 ? W4.CA8_A(done, total) : 'Download stopped.'}</p>
          {j.bytesVerifiedOnDisk && j.bytesDone > 0 ? <p className="m">{W4.CA8_B}</p> : null}
          <div className="actions">
            {btn(W4.CA8_ACTION, () => dl.resume(j.id), true)}
            {btn(W4.CA8_QUIET, remove)}
          </div>
        </div>
      );
    case "stalled":
      return (
        <div className={card}>
          {titleBlock}
          {rail(0)}
          <p className="b">{W4.CA7_A}</p>
          {j.bytesVerifiedOnDisk ? <p className="m">{W4.CA7_B(done, total)}</p> : null}
          <div className="actions">{btn(W4.CA7_ACTION, onOpen, true)}</div>
        </div>
      );
    case "queued":
      return (
        <div className={card}>
          {titleBlock}
          <p className="b">{W4.CB8_A}</p>
          {j.queuedBehind ? <p className="m">{W4.CB8_B(j.queuedBehind, j.name)}</p> : null}
        </div>
      );
    case "unwatched":
      return (
        <div className={card}>
          {titleBlock}
          <p className="m">{W4.UNWATCHED_Q}</p>
          <p className="b">{W4.UNWATCHED_B}</p>
          <div className="actions">
            {btn(W4.UNWATCHED_ACTION, () => dl.checkUnwatched(j.id), true)}
            {del}
          </div>
        </div>
      );
    case "checkUnavailable":
      return (
        <div className={card}>
          {titleBlock}
          <p className="m">{W4.UNWATCHED_Q}</p>
          <p className="b">{W4.UNWATCHED_NO_FP}</p>
          <div className="actions">{del}</div>
        </div>
      );
    // Keep recovery beside the state; details remain available for diagnosis.
    case "diskFull":
      return <div className={card}>{titleBlock}{rail(0)}<p className="b">{stateLine(j)}</p><p className="m">Free some space, then try again.</p><div className="actions">{recovery('Try again', () => dl.resume(j.id))}{btn(W5.DISKFULL_BTN, () => { window.location.hash = '/app/settings/downloads'; })}{btn('Download details', onOpen)}</div></div>;
    case "partialVanished":
    case "hashResume":
    case "mismatch":
      return <div className={card}>{titleBlock}{rail(j.state === 'partialVanished' ? 0 : 1)}
        <p className="b">{stateLine(j)}</p>
        <p className="m">{j.state === 'partialVanished' ? 'Start this download again from the beginning.' : 'The saved bytes cannot be used. Download and check the file again.'}</p>
        <div className="actions">{recovery('Download again', () => dl.restartFresh(j.id))}{btn('Download details', onOpen)}</div>
      </div>;
    case "checkFailed":
      return <div className={card}>{titleBlock}{rail(1)}<p className="b">{stateLine(j)}</p>
        <div className="actions">{j.expectedSha256 ? recovery('Check file again', () => dl.recheck(j.id)) : null}{btn('Download details', onOpen)}</div>
      </div>;
  }
}

/**
 * The Downloads surface: W4's F4-DL list (`w4/Downloads`) over the ONE download
 * record, and W2's F4 rail for the selected job (`#/app/downloads/{id}`).
 * Both read `download_list` + `download://job`; the downloader writes them.
 */
import { useEffect, useRef, useState } from "react";
import { DOWNLOAD_DELETED } from "../lib/download-events";
import { W2 } from "../lib/locks-w2w5";
import { api, type Job } from "../lib/bridge";
import { fmtGb } from "../lib/format";
import { Rail } from "./Rail";
import { Downloads } from "../w4/Downloads";
import type { ModelLink } from "../lib/model-link";

export function useJobs(initial?: Job[]) {
  const [jobs, setJobs] = useState<Job[]>(initial ?? []);
  const deleted = useRef(new Set<string>());
  useEffect(() => {
    const remove = (event: Event) => { const id = (event as CustomEvent<string>).detail; deleted.current.add(id); setJobs(all => all.filter(job => job.id !== id)); };
    window.addEventListener(DOWNLOAD_DELETED, remove);
    let un: (() => void) | undefined;
    let alive = true;
    if (!initial) {
      api.downloads.list().then(rows => { if (alive) setJobs(all => { const known = new Set(all.map(job => job.id)); return [...all, ...rows.filter(job => !known.has(job.id) && !deleted.current.has(job.id))]; }); });
      api.downloads.onJob((j) => { if (!deleted.current.has(j.id)) setJobs((all) => (all.some((x) => x.id === j.id) ? all.map((x) => (x.id === j.id ? j : x)) : [...all, j])); }).then((u) => { if (alive) un = u; else u(); });
    }
    return () => { alive = false; un?.(); window.removeEventListener(DOWNLOAD_DELETED, remove); };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);
  return [jobs, setJobs] as const;
}

export function stateLine(j: Job): string {
  const total = j.bytesTotal ? fmtGb(j.bytesTotal) : "";
  const done = fmtGb(j.bytesDone);
  const pct = j.bytesTotal ? Math.floor((j.bytesDone / j.bytesTotal) * 100) : 0;
  switch (j.state) {
    case "getting":
      return j.bytesTotal ? W2.S2(pct, done, total) : W2.CONNECTING;
    case "connecting":
      return W2.CONNECTING;
    case "checking":
      return W2.S15;
    case "ready":
      return W2.CHECKED;
    case "paused":
      return W2.S6(done, total);
    case "queued":
      return W2.QUEUED;
    case "failed":
      return j.strikes >= 3 ? W2.STRIKE_HEAD(pct) : W2.FAILED_HEAD;
    case "cancelled":
      return j.bytesVerifiedOnDisk && j.bytesDone > 0 ? W2.CANCELLED_HEAD(done, total) : "Download stopped.";
    case "offline":
      return W2.OFFLINE_MID;
    case "diskFull":
      return W2.S8_HEAD;
    case "stalled":
      return W2.STALLED_HEAD;
    case "interrupted":
      return W2.INTERRUPTED;
    case "partialVanished":
      return 'The saved part of this download is missing. Start the download again.';
    case "hashResume":
      return 'The saved part could not be reused. Choose Download again.';
    case "mismatch":
      return W2.S17_HEAD;
    case "checkFailed":
      return W2.S18_HEAD;
    case "unwatched":
      return "This file still needs a check.";
    case "checkUnavailable":
      return "The file check is unavailable.";
  }
}

export function DownloadsSurface({
  jobId,
  os,
  onSelect,
  onBrowse,
  onOpenLibrary,
  onStartChatting,
  fixtureJobs,
  recentModelLink = null,
  onOpenModelLink,
  onDismissModelLink,
  backLabel = "‹ Downloads",
}: {
  /** HB_SIMPLE_APP passes "‹ My models". */
  backLabel?: string;
  recentModelLink?: ModelLink | null;
  onOpenModelLink?: (link: ModelLink) => void;
  onDismissModelLink?: () => void;
  jobId: string | null;
  os: string;
  onSelect: (id: string | null) => void;
  onBrowse: () => void;
  onOpenLibrary: () => void;
  onStartChatting: (modelId: string) => void;
  fixtureJobs?: Job[];
}) {
  const [jobs, setJobs] = useJobs(fixtureJobs);
  const job = jobId ? jobs.find((j) => j.id === jobId) ?? null : null;

  if (job) {
    return (
      <div>
        <div className="page" style={{ paddingBottom: 0 }}>
          <button className="back" onClick={() => onSelect(null)}>
            {backLabel}
          </button>
        </div>
        <Rail
          job={job}
          os={os}
          onOpenLibrary={onOpenLibrary}
          onStartChatting={onStartChatting}
          onDeleted={() => {
            setJobs((all) => all.filter((j) => j.id !== job.id));
            onSelect(null);
          }}
        />
      </div>
    );
  }

  const list = <Downloads jobs={jobs} os={os} onOpen={(id) => onSelect(id)} onOpenLibrary={onOpenLibrary} onBrowse={onBrowse} />;
  if (!recentModelLink || !onOpenModelLink) return list;
  return (
    <div>
      <section className="page" style={{ paddingBottom: 0 }} aria-label="Model link" data-testid="recent-model-link">
        <p className="quiet">Opened from a model link</p>
        <p className="body" style={{ overflowWrap: "anywhere" }}>{recentModelLink.repo}</p>
        <div className="model-actions">
          <button className="btn-sm" onClick={() => onOpenModelLink(recentModelLink)}>Open this model</button>
          {onDismissModelLink ? <button className="btn-quiet" onClick={onDismissModelLink}>Dismiss</button> : null}
        </div>
      </section>
      {list}
    </div>
  );
}

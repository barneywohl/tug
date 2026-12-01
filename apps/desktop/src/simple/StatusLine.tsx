import type { Status } from "../lib/simple-app";

/** One status in the shared words (Ready, Working, Waiting, Needs you, Checked, Couldn’t finish). */
export function StatusLine({ status, className = "" }: { status: Status; className?: string }) {
  return (
    <p className={`status-line status-${status.tone} ${className}`.trim()} data-status={status.word}>
      <span className="status-word">{status.word}</span>
      <span className="status-detail">{status.detail}</span>
    </p>
  );
}

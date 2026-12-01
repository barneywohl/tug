/**
 * The notify door's card — BHD-DESK-N1 / N2 / N-SWAP (BIG_HELP_LOCKS_DELTA §C item 1).
 *
 * One slot, one chrome, a copy-only swap on NOTIFY_WIRED (convergence.ts):
 *   - PARKED (this build): BHD-DESK-N1 — `We can’t tell you yet.` + the honest
 *     body. Collects nothing, sends nothing, stores nothing. The door that opens
 *     it is a toggle (aria-expanded; click again or Esc closes) — the frame has
 *     no close button, so none is added.
 *   - WIRED (founder's notify-resume call + the real two-email backend):
 *     BHD-DESK-N2 — the email capture, then `Check your inbox` binding the
 *     entered address. `submit` is the ONLY network step; it is injected so the
 *     build never carries a pretend backend.
 */
import { useState } from "react";
import { W2 } from "../lib/locks-w2w5";
import { NOTIFY_WIRED } from "../lib/convergence";

/** BHD-DESK-N1 — the parked-honest card. */
export function ParkedNotifyCard() {
  return (
    <div className="panel neutral parked notify-card" role="status">
      <p className="ph">{W2.N1_HEAD}</p>
      <p style={{ margin: 0 }}>{W2.N1_BODY}</p>
    </div>
  );
}

/** BHD-DESK-N2 — capture → pending. Renders only on the wired branch (or a review route). */
export function NotifyCaptureCard({
  submit,
  initialPending,
}: {
  submit: (email: string) => Promise<void>;
  /** Review only: render the pending state for this address. */
  initialPending?: string;
}) {
  const [email, setEmail] = useState("");
  const [pending, setPending] = useState<string | null>(initialPending ?? null);
  const [busy, setBusy] = useState(false);
  if (pending !== null) {
    return (
      <div className="panel neutral parked notify-card" role="status">
        <p className="ph">{W2.N2_PENDING_HEAD}</p>
        <p style={{ margin: 0 }}>{W2.N2_PENDING_BODY(pending)}</p>
      </div>
    );
  }
  const valid = /^[^\s@]+@[^\s@]+\.[^\s@]+$/.test(email.trim());
  const go = async () => {
    if (!valid || busy) return;
    setBusy(true);
    try {
      await submit(email.trim());
      setPending(email.trim());
    } finally {
      setBusy(false);
    }
  };
  return (
    <form
      className="panel neutral parked notify-card"
      onSubmit={(e) => {
        e.preventDefault();
        void go();
      }}
    >
      <p className="ph">{W2.N2_HEAD}</p>
      <label className="notify-email">
        <span>{W2.N2_EMAIL}</span>
        <input type="email" autoComplete="email" value={email} onChange={(e) => setEmail(e.target.value)} />
      </label>
      <p style={{ margin: 0 }}>{W2.N2_CONTRACT}</p>
      <p className="quiet" style={{ margin: 0 }}>
        {W2.N2_FINE}
      </p>
      <div className="actions">
        <button className="btn sm" type="submit" disabled={!valid || busy}>
          {W2.N2_PRIMARY}
        </button>
      </div>
    </form>
  );
}

/**
 * The swap. `wired` defaults to the build constant; review routes pass it.
 * The live build has no notify backend, so `submit` is only ever provided by a
 * review fixture — with NOTIFY_WIRED=false the capture card is unreachable live.
 */
export function NotifyDoorCard({
  wired = NOTIFY_WIRED,
  submit,
  initialPending,
}: {
  wired?: boolean;
  submit?: (email: string) => Promise<void>;
  initialPending?: string;
}) {
  if (wired && submit) return <NotifyCaptureCard submit={submit} initialPending={initialPending} />;
  return <ParkedNotifyCard />;
}

/**
 * The quiet door + its card, as one toggle (the door stays visible above the
 * card, as in the frame). Esc closes.
 */
export function NotifyDoor({
  label,
  open,
  onToggle,
  wired,
  submit,
  initialPending,
}: {
  label: string;
  open: boolean;
  onToggle: (open: boolean) => void;
  wired?: boolean;
  submit?: (email: string) => Promise<void>;
  initialPending?: string;
}) {
  return (
    <div
      className="notify-door"
      onKeyDown={(e) => {
        if (e.key === "Escape" && open) onToggle(false);
      }}
    >
      <button className="btn-quiet" aria-expanded={open} onClick={() => onToggle(!open)}>
        {label}
      </button>
      {open ? <NotifyDoorCard wired={wired} submit={submit} initialPending={initialPending} /> : null}
    </div>
  );
}

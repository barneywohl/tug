/**
 * F10-6 · About (+ Account). Frames: convergence w1w_about (W1-ABOUT-2),
 * acct-localfirst / i21_b_account (N-W5-15, Branch B).
 *
 * W1-ABOUT-2 re-locks the body: `Built with Tauri. Programs run on this Mac
 * with llama.cpp.` — the Jan lineage (L-W5-28/29) was verified FALSE for this
 * build and is killed with its fork-notice link. `[Read the license]`
 * (W1-ABOUT-3) renders only when a LICENSE ships in the bundle. The feedback
 * row stays removed (R-3). The logo is the pixel-faithful mark. `{size}` is measured at render (N-W5-16). Sign-in is not real
 * in this version → the local-first Account row ships (FC-W5-2, N-W5-15).
 * Held/omitted on purpose: the feedback sheet (destination BR-NC-1 is a founder
 * call — no "sent" claim without a real send) and the L12/L13 help articles
 * (not in this package).
 */
import { useState } from "react";
import { W5 } from "../lib/locks-w2w5";
import { api, type SettingsView, type UpdateCheckView } from "../lib/bridge";
import { fmtGb } from "../lib/format";
import { applyMachineSlot } from "../lib/strings";
import { CommunityAbout } from "../community/CommunityLinks";
import shipMark from "../../src-tauri/icons/128x128.png";

export function About({ view, os, onBack, onAccount }: { view: SettingsView | null; os: string; onBack: () => void; onAccount: () => void }) {
  const slot = (t: string) => applyMachineSlot(t, os);
  const [check, setCheck] = useState<UpdateCheckView | null>(null);
  const [checking, setChecking] = useState(false);
  const version = view?.bundleVersion ?? "";
  return (
    <div className="page">
      <button className="back" onClick={onBack}>
        {W5.BACK_SETTINGS}
      </button>
      <div className="about-head">
        <img className="about-mark" src={shipMark} alt="" aria-hidden="true" />
        <div>
          <h2>{version ? `Tug Community ${version}` : "\u00a0"}</h2>
          <p className="body about-built">{slot(W5.ABOUT_BUILT)}</p>
          <p className="quiet">Copyright 2026 Barney Wohl. Apache License 2.0.</p>
          {/* W1-ABOUT-3 `[Read the license]` renders only when a LICENSE ships in the
              bundle (convergence.ts LICENSE_IN_BUNDLE). None ships today → no button,
              never a link to someone else's license text. */}
          <div className="about-check">
            <button
              className="qbtn"
              disabled={checking}
              onClick={() => {
                setChecking(true);
                api
                  .updateCheck()
                  .then(setCheck)
                  .catch(() => setCheck({ outcome: null, error: { kind: "unreachable", detail: "" }, checkedAt: null, bannerAvailable: false }))
                  .finally(() => setChecking(false));
              }}
            >
              {W5.ABOUT_CHECK}
            </button>
          </div>
          {checking ? (
            <p className="quiet" role="status">
              {W5.UPD_CHECKING} {W5.UPD_CHECKING_Q}
            </p>
          ) : null}
          {check?.error ? <p className="quiet">{check.error.kind === "offline" ? W5.UPD_OFFLINE : `${W5.UPD_SERVERDOWN} ${W5.UPD_INTACT}`}</p> : null}
          {check?.outcome?.kind === "upToDate" ? <p className="quiet">{W5.UPTODATE(check.outcome.newest, "just now")}</p> : null}
        </div>
      </div>

      <CommunityAbout />

      <div className="rows">
        <button className="row" type="button" onClick={onAccount}><span className="lab">Updates</span></button>
      </div>

      <p className="sec">Chat</p>
      <p className="quiet">Saved conversations, search, export and per-chat system instructions are available in Chat. Files and questions stay on this computer.</p>

      <p className="sec">{W5.ABOUT_REMOVING}</p>
      {view ? (
        <p className="quiet">
          {slot(W5.ABOUT_UNINSTALL(fmtGb(view.programsBytes)))}{" "}
          <button className="inline-link" onClick={() => api.revealDownloads()}>
            {W5.ABOUT_SHOW_WHERE}
          </button>
        </p>
      ) : null}
    </div>
  );
}

export function Account({ onBack }: { onBack: () => void }) {
  return (
    <div className="page">
      <button className="back" onClick={onBack}>
        {W5.BACK_ABOUT}
      </button>
      <h2>{W5.ACCT_TITLE}</h2>
      <p className="hero-line">{W5.ACCT_LOCAL_1}</p>
      <p className="body">{W5.ACCT_LOCAL_2}</p>
    </div>
  );
}

import { useState } from "react";
import { api } from "../lib/bridge";
import { communityLinks, rememberStarAction } from "./engagement.mjs";

declare const __TUG_COMMUNITY_LICENSE__: string;

export const launchLinks = communityLinks({
  repo: import.meta.env.VITE_TUG_COMMUNITY_REPOSITORY,
  privacy: import.meta.env.VITE_TUG_COMMUNITY_PRIVACY_URL,
});

const licence = __TUG_COMMUNITY_LICENSE__;

export function CommunityAbout() {
  const [showLicence, setShowLicence] = useState(false);
  if (!launchLinks && typeof licence !== "string") return null;
  return <section aria-label="Community">
    <div className="rows">
      {launchLinks ? <>
        <button className="row" type="button" onClick={() => void api.openUrl(launchLinks.source)}><span className="lab">Source code</span></button>
        <button className="row" type="button" onClick={() => void api.openUrl(launchLinks.issues)}><span className="lab">Report an issue</span></button>
      </> : null}
      {typeof licence === "string" ? <>
        <button className="row" type="button" aria-expanded={showLicence} onClick={() => setShowLicence(!showLicence)}><span className="lab">Licences</span></button>
        {showLicence ? <pre style={{ whiteSpace: "pre-wrap" }}>{licence}</pre> : null}
      </> : null}
      {launchLinks ? <>
        <button className="row" type="button" onClick={() => void api.openUrl(launchLinks.privacy)}><span className="lab">Privacy</span></button>
        <button className="row" type="button" onClick={() => void api.openUrl(launchLinks.source)}><span className="lab">Star on GitHub</span></button>
      </> : null}
    </div>
  </section>;
}

export function CommunityStarCard({ onDismiss }: { onDismiss: () => void }) {
  if (!launchLinks) return null;
  const repo = launchLinks.source;
  const finish = (action: "star" | "not-now" | "never") => {
    rememberStarAction(localStorage, action);
    onDismiss();
    if (action === "star") void api.openUrl(repo);
  };
  return <aside className="pa-card" aria-label="Support Tug on GitHub">
    <p className="b">If Tug has helped, you can star it on GitHub.</p>
    <div className="actions">
      <button className="btn-sm" type="button" onClick={() => finish("star")}>Star</button>
      <button className="btn-quiet" type="button" onClick={() => finish("not-now")}>Not now</button>
      <button className="btn-quiet" type="button" onClick={() => finish("never")}>Don’t ask again</button>
    </div>
  </aside>;
}

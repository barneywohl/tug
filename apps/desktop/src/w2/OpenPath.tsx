/**
 * Move 19: the honest path when a model can't be downloaded here right now.
 * Says what access is needed (only when the server says the maker gates it),
 * links to the maker's page to ask, and names the closest open model that
 * runs on this computer now. Hugging Bay never bypasses a gate. Opening the
 * alternative only navigates; its download still needs the usual tap and checks.
 */
import { useEffect, useState } from "react";
import { api, type Program } from "../lib/bridge";
import { makerOf, openAlternative, type ArtifactAccess } from "../lib/model-access";
import { bundledTarget } from "../home/bundled-models";
import type { ChatTarget } from "../w1/ChatHandoff";
import { fmtGb } from "../lib/format";
import { friendlyModelName, friendlyRepoName } from "../lib/friendly-name";

async function openMakerPage(url: string) {
  try { const { openUrl } = await import("@tauri-apps/plugin-opener"); await openUrl(url); } catch { window.open(url, "_blank", "noopener"); }
}

export function OpenPath({ program, programs, memoryBytes, os, onOpenProgram, onOpenTarget, access: fixedAccess }: {
  program: Program;
  programs: Program[];
  memoryBytes: number;
  os: string;
  onOpenProgram?: (id: string) => void;
  /** The bundled file opens the checked chat handoff pinned to its exact file and SHA-256. */
  onOpenTarget?: (target: ChatTarget) => void;
  /** Review fixtures only. */
  access?: ArtifactAccess | null;
}) {
  const [access, setAccess] = useState<ArtifactAccess | null>(fixedAccess ?? null);
  useEffect(() => {
    if (fixedAccess !== undefined) return;
    let alive = true;
    api.artifactAccess(program.id).then(a => { if (alive) setAccess(a); }).catch(() => { /* the line just stays hidden */ });
    return () => { alive = false; };
  }, [program.id, fixedAccess]);
  const machine = os === "macos" ? "Mac" : os === "windows" ? "PC" : "computer";
  const alt = openAlternative(program, programs, memoryBytes);
  const altId = alt.kind === "catalog" ? alt.program.id : alt.model.id;
  const altName = alt.kind === "catalog"
    ? (alt.program.name ? friendlyModelName(alt.program.name) : friendlyRepoName(alt.program.repo))
    : friendlyModelName(alt.model.label);
  const altBytes = alt.kind === "catalog" ? alt.program.fileSizeBytes : alt.model.sizeBytes;
  const altSha = alt.kind === "bundled" ? alt.model.sha256 : alt.program.sampleFiles?.find(f => f.path === alt.program.fileName)?.sha256 ?? null;
  const altLicense = alt.kind === "bundled" ? "License: Apache 2.0" : alt.program.licenseLabel || null;
  const gated = access?.gated === true;
  const maker = makerOf(access?.repoId ?? program.repo);
  const onHf = !access?.provider || access.provider === "huggingface";
  const site = onHf ? "Hugging Face" : "the maker’s site";
  const canOpen = alt.kind === "bundled" ? !!onOpenTarget : !!onOpenProgram;
  const openAlt = () => alt.kind === "bundled" ? onOpenTarget?.(bundledTarget(alt.model)) : onOpenProgram?.(alt.program.id);
  return <section className="open-path" data-testid="open-path" aria-label="Other ways to run this">
    {gated ? <>
      <p className="hero-line" data-testid="gated-line">{maker} asks people to request access to this model first.</p>
      <p className="quiet">To get it: sign in on {site}, open the model page, and accept {maker}’s terms. Approval is up to {maker}. Hugging Bay never skips this step.</p>
      {access?.upstreamUrl ? <button className="btn-quiet" data-testid="gated-request" onClick={() => { void openMakerPage(access.upstreamUrl!); }}>Request access on {onHf ? "Hugging Face" : "the maker’s site"} ↗</button> : null}
    </> : null}
    {canOpen && altId !== program.id ? <div className="open-path-alt" data-testid="open-alternative">
      <p className="eyebrow">{memoryBytes > 0 ? `Fits this ${machine} and is ready now` : "Ready now"}</p>
      <p><strong>{altName}</strong>{altBytes ? ` · ${fmtGb(altBytes)}` : ""}{altLicense ? ` · ${altLicense}` : ""}</p>
      <p className="quiet">{gated ? "A similar model you can use while you wait." : "A model you can download and chat with today."}{altSha ? ` File checked against SHA-256 ${altSha.slice(0, 12)}… before it runs.` : " Each file is checked before it runs."}</p>
      <button className="btn sm" data-testid="open-alternative-go" onClick={openAlt}>{alt.kind === "bundled" ? `Get ${altName}` : `See ${altName}`}</button>
    </div> : null}
  </section>;
}

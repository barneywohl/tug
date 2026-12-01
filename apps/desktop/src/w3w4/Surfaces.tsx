/**
 * W3 + W4 surface registration. The app shell delegates the Chat, Library and
 * Answers surfaces here (route registration + nav stay in the shell).
 * Discover, Downloads (W4's list inside W2's `DownloadsSurface`) and Settings
 * are routed by the shell directly.
 */
import { useEffect, useState } from "react";
import { api, type MeasuredModel } from "../lib/api";
import { getLaunchContext } from "../lib/tauri";
type SurfaceKey = "chat" | "library" | "answers" | "discover";



import type { ModelLink } from "../lib/model-link";
import { isLibraryChatCandidate } from "../lib/chat-model";

import { deferredPage } from "../lib/deferred-page";
const chatPage = deferredPage(async () => ({ default: (await import("../w3/Chat")).Chat }));
const libraryPage = deferredPage(async () => ({ default: (await import("../w4/Library")).Library }));
const answersPage = deferredPage(async () => ({ default: (await import("../w4/Answers")).Answers }));
const Chat = chatPage.Page;
const Library = libraryPage.Page;
const Answers = answersPage.Page;
/** Navigation intent loads code only, never a chat/session or library read. */
export function warmW3W4Page(surface: string) {
  if (surface === "chat") chatPage.warm();
  else if (surface === "library") libraryPage.warm();
  else if (surface === "answers") answersPage.warm();
}

export const W3W4_SURFACES: ReadonlySet<string> = new Set(["chat", "library", "answers"]);

export function W3W4Surface({
  surface,
  sub,
  onNavigate,
  onRoute,
  onQuestions,
  requestedModelId,
  onRequestModel,
  recentModelLink = null,
  onOpenModelLink,
  onDismissModelLink,
}: {
  surface: SurfaceKey;
  sub?: string | null;
  onNavigate: (s: SurfaceKey) => void;
  onRoute?: (route: string) => void;
  onQuestions?: () => void;
  requestedModelId: string | null;
  onRequestModel: (id: string | null) => void;
  recentModelLink?: ModelLink | null;
  onOpenModelLink?: (link: ModelLink) => void;
  onDismissModelLink?: () => void;
}) {
  const [models, setModels] = useState<MeasuredModel[] | null>(null);
  const [os, setOs] = useState("macos");
  const chatThreadsEnabled = true;
  const chatWithFilesEnabled = true;

  useEffect(() => {
    getLaunchContext().then((c) => setOs(c.osFamily)).catch(() => {});
  }, []);
  useEffect(() => {
    if (surface !== "chat") return;
    // On a committed route, overlap module assets with the independent read.
    chatPage.warm();
    api.libraryGet().then((v) => setModels(v.models)).catch(() => setModels([]));
  }, [surface]);

  switch (surface) {
    case "chat":
      if (models === null) return <div className="page" aria-busy="true" />;
      return (
        <Chat
          models={models.filter(isLibraryChatCandidate)}
          os={os}
          onDiscover={() => onNavigate("discover")}
          onLibrary={() => onNavigate("library")}
          requestedModelId={requestedModelId}
          onRequestedModelDone={() => onRequestModel(null)}
          chatThreadsEnabled={chatThreadsEnabled}
          chatWithFilesEnabled={chatWithFilesEnabled}
        />
      );
    case "library":
      return (
        <>
        {recentModelLink && onOpenModelLink ? <section className="page" style={{ paddingBottom: 0 }} aria-label="Model link" data-testid="recent-model-link">
          <p className="quiet">Opened from a model link</p>
          <p className="body" style={{ overflowWrap: "anywhere" }}>{recentModelLink.repo}</p>
          <div className="model-actions"><button className="btn-sm" onClick={() => onOpenModelLink(recentModelLink)}>Open this model</button>
            {onDismissModelLink ? <button className="btn-quiet" onClick={onDismissModelLink}>Dismiss</button> : null}</div>
        </section> : null}
        <Library key={sub || "library"} initialTab={sub || "downloaded"} os={os} onRoute={onRoute}
          onChat={(id) => {
            onRequestModel(id);
            onNavigate("chat");
          }}
          onBrowse={() => onNavigate("discover")}
          onOpenAnswer={() => {}}
        />
        </>
      );
    case "answers":
      return <Answers onDiscover={() => onNavigate("discover")} onQuestions={onQuestions} />;
    default:
      return null;
  }
}

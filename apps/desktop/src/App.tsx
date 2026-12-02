import { Suspense, useEffect, useState } from "react";
import { api, type SettingsView } from "./lib/bridge";
import { getLaunchContext } from "./lib/tauri";
import { useHashRoute } from "./lib/router";
import { useDailyUpdateCheck } from "./lib/dailyUpdateCheck";
import { deferredPage } from "./lib/deferred-page";
import { openedFilesApi } from "./lib/open-file";

const ChatLibrary = deferredPage(async () => ({ default: (await import("./w3w4/Surfaces")).W3W4Surface })).Page;
const Discover = deferredPage(async () => ({ default: (await import("./w2/DiscoverSurface")).DiscoverSurface })).Page;
const Downloads = deferredPage(async () => ({ default: (await import("./w2/DownloadsSurface")).DownloadsSurface })).Page;
const About = deferredPage(async () => ({ default: (await import("./w5/About")).About })).Page;
const Updates = deferredPage(async () => ({ default: (await import("./w5/Updates")).Updates })).Page;
const LocalModelReview = deferredPage(async () => ({ default: (await import("./community/LocalModelReview")).LocalModelReview })).Page;

const destinations = [
  ["chat", "Chat"],
  ["discover", "Discover"],
  ["library", "Library"],
  ["downloads", "Downloads"],
  ["about", "About"],
] as const;

export default function App() {
  const [route, navigate] = useHashRoute();
  const [, , requested, ...parts] = route.split("/");
  const surface = requested === "tug" || requested === "ask" || !requested ? "chat" : requested;
  const sub = parts.join("/") || null;
  const [os, setOs] = useState("macos");
  const [view, setView] = useState<SettingsView | null>(null);
  const [requestedModelId, setRequestedModelId] = useState<string | null>(null);
  const [openFiles, setOpenFiles] = useState<string[]>([]);
  const go = (destination: string) => {
    setOpenFiles([]);
    navigate(`/app/${destination}`);
  };
  const startChat = (id: string | null) => {
    setRequestedModelId(id);
    go("chat");
  };

  useEffect(() => {
    void getLaunchContext().then(context => setOs(context.osFamily));
  }, []);
  useEffect(() => {
    let active = true;
    let unsubscribe = () => {};
    const drain = () => {
      if (!active) return;
      void openedFilesApi.drain().then(paths => {
        if (active && paths.length) setOpenFiles(current => [...new Set([...current, ...paths])]);
      }).catch(error => console.warn("Could not read opened model files", error));
    };
    void openedFilesApi.onOpened(drain).then(stop => {
      if (!active) { stop(); return; }
      unsubscribe = stop;
      drain();
    }).catch(error => console.warn("Could not listen for opened model files", error));
    return () => { active = false; unsubscribe(); };
  }, []);
  const refreshSettings = () => void api.settingsView().then(setView).catch(() => {});
  useEffect(() => {
    if (surface === "about" || surface === "updates") refreshSettings();
  }, [surface]);
  useDailyUpdateCheck(view?.prefs?.automaticUpdateChecksOff === false);

  let page;
  switch (surface) {
    case "discover":
      page = <Discover programId={sub} os={os} onNavigate={navigate} onRequestModel={setRequestedModelId} />;
      break;
    case "downloads":
      page = <Downloads jobId={sub} os={os} onSelect={id => go(id ? `downloads/${id}` : "downloads")}
        onBrowse={() => go("discover")} onOpenLibrary={() => go("library")} onStartChatting={startChat} />;
      break;
    case "about":
      page = <About view={view} os={os} onBack={() => go("chat")} onAccount={() => go("updates")} />;
      break;
    case "updates":
      page = <Updates prefs={view?.prefs ?? null} bundleVersion={view?.bundleVersion} onBack={() => go("about")} onOpenModels={() => go("library")} onChecked={refreshSettings} />;
      break;
    case "answers":
    case "library":
    case "chat":
    default:
      page = <ChatLibrary surface={surface === "library" || surface === "answers" ? surface : "chat"}
        sub={sub} onNavigate={go} onRoute={navigate} requestedModelId={requestedModelId} onRequestModel={setRequestedModelId} />;
  }

  return <div className="tug-community">
    <nav aria-label="Main navigation">
      {destinations.map(([id, label]) => <button key={id} type="button" className="qbtn"
        aria-current={surface === id ? "page" : undefined} onClick={() => go(id)}>{label}</button>)}
    </nav>
    <main id="main-content">
      <Suspense fallback={<p className="page" role="status">Loading…</p>}>
        {openFiles.length ? <LocalModelReview paths={openFiles} onClose={() => setOpenFiles([])}
          onImported={path => {
            setOpenFiles(current => current.filter(file => file !== path));
            navigate("/app/library");
          }} /> : page}
      </Suspense>
    </main>
  </div>;
}

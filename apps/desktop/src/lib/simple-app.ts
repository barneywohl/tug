/** Simple by default; power features remain under Settings > More. */
import { useSyncExternalStore } from "react";
import type { Job, DlState } from "./bridge";
import type { MeasuredModel } from "./api";
import { formatBytes } from "./api";
import { plainDownloadError } from "./downloadErrors";
import { modelFilePresent } from "./chat-model";
import { W4 } from "./locks-w3w4";

let override: boolean | null = null;
/** Tests and headless review only. */
export function __setSimpleAppForTest(v: boolean | null) {
  override = v;
}
const SHOW_ALL_KEY = "hb:show-all-controls";
const MODE_CHANGED = "hb:simple-app-changed";
let memoryShowAll: boolean | null = null;

export function simpleAppEnabled(): boolean {
  if (override !== null) return override;
  let showAll = memoryShowAll;
  try {
    const stored = window.localStorage.getItem(SHOW_ALL_KEY);
    showAll = stored === "true" ? true : stored === "false" ? false : null;
  } catch { /* Storage may be unavailable. */ }
  if (showAll !== null) return !showAll;
  return typeof __HB_SIMPLE_APP__ === "undefined" || __HB_SIMPLE_APP__;
}

export function setShowAllControls(showAll: boolean) {
  memoryShowAll = showAll;
  try { window.localStorage.setItem(SHOW_ALL_KEY, String(showAll)); } catch { /* Keep this session usable. */ }
  window.dispatchEvent(new Event(MODE_CHANGED));
}

function subscribe(listener: () => void) {
  window.addEventListener(MODE_CHANGED, listener);
  window.addEventListener("storage", listener);
  return () => {
    window.removeEventListener(MODE_CHANGED, listener);
    window.removeEventListener("storage", listener);
  };
}

export function useSimpleApp() {
  return useSyncExternalStore(subscribe, simpleAppEnabled, () => true);
}

/** Surfaces that only exist in the simple shell. */
export const SIMPLE_ONLY_SURFACES = ["home", "my-models"] as const;

/** Old routes keep working: they open the merged screens. */
export function resolveSurface(surface: string, _simple: boolean): string {
  if (surface === "my-models") return "library";
  if (surface === "home") return "tug";
  return surface;
}

export type NavItem = { key: string; label: string };

/** Four primary destinations; power controls retain their routes. */
export function navItems(opts: {
  simple: boolean;
  os: string;
  base: NavItem[];
  orchestrator?: NavItem | null;
}): NavItem[] {
  const { simple, base, orchestrator } = opts;
  if (!simple) {
    if (!orchestrator) return base;
    return [...base.slice(0, -1), orchestrator, base[base.length - 1]];
  }
  // Teach (Mac only) and Labs/Orchestrator live under Settings > More.
  return [
    { key: "discover", label: "Discover" },
    { key: "chat", label: "Chat" },
    { key: "my-models", label: "Library" },
    { key: "settings", label: "Settings" },
  ];
}

/** Surfaces reached from Settings > More highlight Settings. */
export function navCurrent(surface: string, simple: boolean): string {
  if (!simple) return surface;
  return surface === "teach" || surface === "orchestrator" ? "settings" : surface;
}

export const teachInMore = (os: string) => os === "macos";

// ---- Shared status words (spec 5.1) --------------------------------------

export type StatusWord = "Ready" | "Working" | "Waiting" | "Needs you" | "Done" | "Checked" | "Couldn’t finish" | "Won’t fit";
export type Status = { word: StatusWord; detail: string; tone: "ok" | "busy" | "wait" | "ask" | "bad" };

const pct = (j: Job) => (j.bytesTotal && j.bytesTotal > 0 ? Math.floor((j.bytesDone / j.bytesTotal) * 100) : 0);
const sizes = (j: Job) => `${formatBytes(j.bytesDone)} of ${formatBytes(j.bytesTotal ?? 0)}`;

export const SIMPLE_COPY = {
  HOME_H: "Home",
  HOME_LEDE: "Chat with a model on this device, or find a new one.",
  HOME_CHAT: "Start chatting",
  HOME_FIND: "Find a model",
  HOME_NEEDS: "Needs you",
  HOME_WORKING: (n: number) => (n === 1 ? "Working on 1 download." : `Working on ${n} downloads.`),
  HOME_SEE: "See My models",
  HOME_OPEN: "Open",
  HOME_QA_H: "Questions people ask",
  MM_H: "My library",
  MM_LEDE: "Everything you’ve downloaded, are downloading, or saved for later, in one place.",
  MM_EMPTY: "You don’t have any models yet.",
  MM_BACK: "‹ My library",
  MORE_ROW: "More",
  MORE_ROW_SUB: "Labs, Teach, sharing and the local server",
  MORE_H: "More",
  MORE_LEDE: "Power features. Nothing here is needed to chat.",
  MORE_TEACH: "Teach",
  MORE_TEACH_SUB: "Teach a small model one job",
  MORE_ADVANCED: "Advanced",
  MORE_ADVANCED_SUB: "Local server, API address, accessibility",
} as const;

/** One status for a download job, in the shared words. */
export function jobStatus(j: Job): Status {
  const s: DlState = j.state;
  switch (s) {
    case "connecting":
      return { word: "Working", detail: "Getting the download ready.", tone: "busy" };
    case "getting":
      return { word: "Working", detail: j.bytesTotal ? `Downloading, ${pct(j)}% (${sizes(j)}).` : "Downloading.", tone: "busy" };
    case "checking":
      return { word: "Working", detail: "Checking the file you just downloaded.", tone: "busy" };
    case "hashResume":
      return { word: "Needs you", detail: "The saved part could not be reused. Choose Download again.", tone: "ask" };
    case "queued":
      return { word: "Waiting", detail: "Until the current download finishes.", tone: "wait" };
    case "paused":
      return { word: "Waiting", detail: j.bytesVerifiedOnDisk ? `Paused with ${sizes(j)} on disk. Resume when you’re ready.` : "Download paused. Resume when you’re ready.", tone: "wait" };
    case "offline":
      return { word: "Waiting", detail: "Until you’re back online. It picks up where it stopped.", tone: "wait" };
    case "interrupted":
      return { word: "Waiting", detail: "Restoring the interrupted download. Saved downloads will pause until you choose Resume.", tone: "wait" };
    case "diskFull":
      return { word: "Needs you", detail: "Your disk is full. Free up space and it continues.", tone: "ask" };
    case "stalled":
      return { word: "Needs you", detail: "No progress for a while. Check what’s wrong.", tone: "ask" };
    case "unwatched":
      return { word: "Ready", detail: "Not checked yet. It can check the file arrived in one piece.", tone: "ok" };
    case "checkUnavailable":
      return { word: "Ready", detail: "Not in catalog, so there’s no fingerprint to check against.", tone: "ok" };
    case "ready":
      return { word: "Checked", detail: "SHA-256 matched the file we expected.", tone: "ok" };
    case "mismatch":
      return { word: "Couldn’t finish", detail: "This file isn’t the one we expected. Don’t use it.", tone: "bad" };
    case "checkFailed":
      return { word: "Couldn’t finish", detail: "We couldn’t run the check on this file. Try the check again.", tone: "bad" };
    case "partialVanished":
      return { word: "Couldn’t finish", detail: "The saved part is missing. Start the download again.", tone: "bad" };
    case "cancelled":
      return { word: "Couldn’t finish", detail: `You stopped it with ${sizes(j)} saved. Resume to keep going.`, tone: "bad" };
    case "failed": {
      const reason = (plainDownloadError(j.failReason) ?? W4.FAILED_REASON_UNKNOWN).replace(/[.]$/, "");
      return { word: "Couldn’t finish", detail: j.strikes >= 3 ? `It keeps stopping at ${pct(j)}%. ${reason}.` : `${reason}.`, tone: "bad" };
    }
  }
}

/** True when a job belongs on Home's "Needs you" list. */
export const jobNeedsYou = (j: Job) => {
  const w = jobStatus(j).word;
  return w === "Needs you" || w === "Couldn’t finish";
};

/** One status for a downloaded model row. */
export function modelStatus(
  m: Pick<MeasuredModel, "appManaged" | "checked" | "fit" | "sizeBytes"> & { importCheck?: "matched" | "mismatched" | null },
  opts: { running?: boolean; machineLabel?: string } = {},
): Status {
  if (opts.running) return { word: "Working", detail: "Running now.", tone: "busy" };
  if (!modelFilePresent(m)) return {
    word: "Needs you", tone: "ask",
    detail: m.appManaged ? "The file is unavailable or empty. Reconnect its drive or download it again."
      : "The original file is unavailable or can’t be measured. Reconnect its drive or choose the file again before running.",
  };
  if (m.fit.class === "tooBig") {
    const have = Math.round(m.fit.machineBytes / 1e9);
    const detail = m.fit.needsBytes ? `Needs about ${Math.ceil(m.fit.needsBytes / 1e9)} GB. This device has ${have} GB.` : "It needs more memory than this device has.";
    return { word: "Won’t fit", detail, tone: "bad" };
  }
  if (m.appManaged) {
    return m.checked
      ? { word: "Checked", detail: "SHA-256 matched the file we expected.", tone: "ok" }
      : { word: "Ready", detail: "Not checked yet.", tone: "ok" };
  }
  if (m.importCheck === "mismatched") return { word: "Needs you", detail: "SHA-256 doesn’t match the catalog. Don’t use it.", tone: "ask" };
  if (m.importCheck === "matched" && m.checked) return { word: "Checked", detail: "SHA-256 matched the catalog.", tone: "ok" };
  return { word: "Ready", detail: "Not in catalog.", tone: "ok" };
}

import { redactStoredText } from "../conductor/custody-storage";
import { redactSecrets } from "../conductor/guard";

/**
 * Tug 0.2.116 (C2-export): one way to save a file the user asked for.
 * In the app: the native save dialog (Rust save_file_native, off the main thread). The desktop webview
 * (WebKitGTK on Linux) ignores anchor downloads, so they wrote nothing while the app said "Saved.".
 * In a plain browser: a download link. Only runs when the user clicks Save or Export.
 */
export type SaveResult =
  | { kind: "saved"; path: string; revealId?: string }
  | { kind: "downloaded"; filename: string }
  | { kind: "cancelled" }
  | { kind: "failed"; reason: string };

export type SaveRequest = {
  fileName: string;
  /** Dialog title, for example "Export workspace". */
  title: string;
  filter: { name: string; extensions: string[] };
  text?: string;
  blob?: Blob;
  mime?: string;
  offerReveal?: boolean;
};

const reason = (e: unknown) => redactSecrets(String(e instanceof Error ? e.message : e ?? ""));

export async function saveFile(req: SaveRequest): Promise<SaveResult> {
  try {
    const safeName = redactSecrets(req.fileName);
    const safeTitle = redactSecrets(req.title);
    const text = req.text ?? "";
    const blobText = req.blob && /^(?:text\/|application\/(?:json|xml|javascript)|image\/svg\+xml)/i.test(req.blob.type)
      ? await req.blob.text() : "";
    if (safeName !== req.fileName || redactStoredText(text) !== text || redactStoredText(blobText) !== blobText) {
      return { kind: "failed", reason: "Remove passwords or other secrets before exporting." };
    }
    if (typeof window !== "undefined" && "__TAURI_INTERNALS__" in window) {
      const payload = req.blob ? { bytes: [...new Uint8Array(await req.blob.arrayBuffer())] } : { text };
      const { invoke } = await import("@tauri-apps/api/core");
      const saved = await invoke<string | { path: string; revealId: string } | null>("save_file_native", {
        fileName: safeName, title: safeTitle, filterName: req.filter.name, extensions: req.filter.extensions, ...payload,
        ...(req.offerReveal ? { offerReveal: true } : {}),
      });
      if (!saved) return { kind: "cancelled" };
      return typeof saved === "string" ? { kind: "saved", path: saved } : { kind: "saved", ...saved };
    }
    const blob = req.blob ?? new Blob([text], { type: req.mime ?? "text/plain;charset=utf-8" });
    const url = URL.createObjectURL(blob);
    const a = document.createElement("a");
    a.href = url; a.download = safeName; a.rel = "noopener";
    document.body.appendChild(a); a.click(); a.remove();
    setTimeout(() => URL.revokeObjectURL(url), 1000);
    return { kind: "downloaded", filename: safeName };
  } catch (e) {
    return { kind: "failed", reason: reason(e) };
  }
}

/** One plain line for what a save did. Never says saved when nothing was written. */
export function saveMessage(r: SaveResult): string {
  if (r.kind === "saved") return `Saved to ${r.path}`;
  if (r.kind === "downloaded") return `Sent ${r.filename} to your browser downloads.`;
  if (r.kind === "cancelled") return "Canceled. No file was saved.";
  return `Could not save. ${r.reason.trim() || "Try again."}`;
}

/** True when a file was written (or handed to the browser). */
export const saveDone = (r: SaveResult) => r.kind === "saved" || r.kind === "downloaded";

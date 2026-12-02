import { isTauri } from "./tauri";
import type { Fit } from "./fit";
import type { Program } from "./bridge";

export type OpenedFileInfo = { path: string; name: string; folder: string; sizeBytes: number; fit: Fit; valid: boolean; libraryModelId: string | null };
export type FileMatch =
  | { kind: "matched"; program: Program; licenseLabel: string }
  | { kind: "mismatched"; program: Program }
  | { kind: "none"; reason: "unknown" | "unreachable" | "noFingerprint" | "otherCopies" | "localOnly" };
export type CheckedFile = { file: OpenedFileInfo; sha256: string; catalogMatch: FileMatch };
export type ImportResult = { modelId: string; alreadyPresent: boolean };
async function invoke<T>(cmd: string, args?: Record<string, unknown>): Promise<T> {
  if (!isTauri) throw new Error("Open the desktop app to use local model files.");
  const { invoke } = await import("@tauri-apps/api/core");
  return invoke<T>(cmd, args);
}
export const openedFilesApi = {
  /** Native selection only; the existing opened-file review still decides Import/Run. */
  pick: () => invoke<boolean>("opened_file_pick"),
  drain: () => isTauri ? invoke<string[]>("opened_files_drain") : Promise.resolve([]),
  info: (path: string) => invoke<OpenedFileInfo>("opened_file_info", { path }),
  check: (path: string) => invoke<CheckedFile>("opened_file_check", { path }),
  checkLocal: (path: string) => invoke<CheckedFile>("opened_file_check_local", { path }),
  lookup: (path: string) => invoke<CheckedFile>("opened_file_lookup", { path }),
  cancel: (path: string) => invoke<void>("opened_file_cancel", { path }),
  import: (path: string, run: boolean) => invoke<ImportResult>("opened_file_import", { path, run }),
  async onOpened(cb: () => void) {
    if (!isTauri) return () => {};
    const { listen } = await import("@tauri-apps/api/event");
    return listen("open-file://gguf", cb);
  },
  async onProgress(cb: (p: { path: string; percent: number }) => void) {
    if (!isTauri) return () => {};
    const { listen } = await import("@tauri-apps/api/event");
    return listen<{ path: string; percent: number }>("open-file://progress", (e) => cb(e.payload));
  },
};

export type OpenFileState = {
  path: string | null; request: number;
  phase: "empty" | "loading" | "checking" | "lookup" | "invalid" | "ready" | "cancelled" | "saving" | "error";
  info: OpenedFileInfo | null; result: CheckedFile | null; percent: number; error: string | null;
};
export const emptyOpenFile: OpenFileState = { path: null, request: 0, phase: "empty", info: null, result: null, percent: 0, error: null };
export type OpenFileAction =
  | { type: "select"; path: string; request: number }
  | { type: "info"; info: OpenedFileInfo; request: number }
  | { type: "progress"; percent: number; request: number }
  | { type: "checked"; result: CheckedFile; request: number }
  | { type: "error"; error: string; request: number }
  | { type: "cancel"; request: number }
  | { type: "lookup"; request: number }
  | { type: "saving"; request: number };
export function openFileReducer(state: OpenFileState, action: OpenFileAction): OpenFileState {
  if (action.type === "select") return { ...emptyOpenFile, phase: "loading", path: action.path, request: action.request };
  if (action.request !== state.request) return state;
  if (action.type === "info") return { ...state, info: action.info, phase: action.info.valid ? "checking" : "invalid" };
  if (action.type === "progress") return state.phase === "checking" ? { ...state, percent: Math.max(state.percent, Math.min(100, Math.max(0, action.percent))) } : state;
  if (action.type === "checked") return (state.phase === "checking" || state.phase === "lookup") ? { ...state, result: action.result, info: action.result.file, phase: "ready", percent: 100 } : state;
  if (action.type === "lookup") return state.phase === "ready" ? { ...state, phase: "lookup" } : state;
  if (action.type === "cancel") return { ...state, phase: "cancelled" };
  if (action.type === "saving") return state.phase === "ready" ? { ...state, phase: "saving" } : state;
  return state.phase === "cancelled" ? state : { ...state, phase: "error", error: action.error };
}
export function canRunOpenedFile(state: OpenFileState): boolean {
  return state.phase === "ready" && state.info?.valid === true && state.info.fit.class === "fits";
}

export const noMatchCopy = {
  unknown: "Not in the catalog.",
  unreachable: "The catalog couldn’t be reached, so the file wasn’t checked.",
  noFingerprint: "The catalog’s copy has no fingerprint to compare.",
  otherCopies: "Other copies with this name are in the catalog, but none matches this file exactly.",
  localOnly: "The file’s SHA-256 was computed on this computer. No catalog comparison was made.",
} as const;
export async function lookUpOpenedFile(state: OpenFileState, dispatch: (action: OpenFileAction) => void, lookup = openedFilesApi.lookup) {
  if (state.phase !== "ready" || !state.result || state.result.catalogMatch.kind === "matched") return;
  dispatch({ type: "lookup", request: state.request });
  try { dispatch({ type: "checked", result: await lookup(state.result.file.path), request: state.request }); }
  catch { dispatch({ type: "error", error: "The catalog couldn’t be reached, so the file wasn’t checked.", request: state.request }); }
}

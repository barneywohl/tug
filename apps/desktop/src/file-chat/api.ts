import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { isTauri } from "../lib/tauri";
import type { MeasuredModel } from "../lib/api";
export type Citation = { number: number; documentId: string; name: string; location: string; page: number; start: number; end: number; quote: string; sourceSha: string; usedSections?: number; totalSections?: number };
export type FileSummary = { id: string; name: string; kind: string; pages: number; sizeBytes?: number; tokenEstimate?: number; image?: boolean; /** SHA-256 computed at import (run receipts). */ sha256?: string };
export type FileView = { documents: FileSummary[]; warnings: string[] };
export type FileBudget = { capacity: number; reserved: number; draftTokens: number; historyTokens: number; attachmentTokens: number; availableTokens: number; strategy: string };
export type FileBytes = { name: string; bytes: Uint8Array };
export type FileProgress = { jobId: string; phase: "scan" | "extract" | "embed" | "download" | "verify" | "search" | "starting" | "remove"; name: string; done: number; total: number };
export type SourcePage = { name: string; location: string; text: string; start: number; end: number };
export type FileStatus = { enabled: boolean; installed: boolean; available: boolean; modelBytes: number };
async function native<T>(command: string, args?: Record<string, unknown>): Promise<T> {
  if (!isTauri) throw new Error("File chat is available in the desktop app. This browser preview cannot read or index files.");
  return invoke<T>(command, args);
}
export const fileApi = {
  status: () => native<FileStatus>("file_chat_status"),
  setEnabled: (enabled: boolean) => native<{ chatWithFiles: boolean }>("prefs_set_chat_with_files", { enabled }),
  install: (jobId: string) => native<void>("file_chat_install", { jobId }),
  import: (chatId: string, paths: string[], jobId: string) => native<FileView>("file_chat_import", { chatId, paths, jobId }),
  importBytes: (chatId: string, files: FileBytes[], jobId: string) => {
    if (!isTauri) return Promise.reject(new Error("File chat is available in the desktop app."));
    // One pasted file (the usual image paste) goes over as-is; only a batch is joined into one body.
    let body = files.length === 1 ? files[0].bytes : new Uint8Array(files.reduce((total, file) => total + file.bytes.byteLength, 0));
    if (files.length !== 1) { let offset = 0; for (const file of files) { body.set(file.bytes, offset); offset += file.bytes.byteLength; } }
    const metadata = JSON.stringify({ chatId, jobId, files: files.map(file => ({ name: file.name, size: file.bytes.byteLength })) })
      .replace(/[^\x20-\x7e]/g, character => `\\u${character.charCodeAt(0).toString(16).padStart(4, "0")}`);
    return invoke<FileView>("file_chat_import_bytes", body, { headers: { "x-hb-files": metadata } });
  },
  budget: (chatId: string, draft: string, contextTokens?: number, editMessageId?: string) => native<FileBudget>("file_chat_budget", { chatId, draft, contextTokens, editMessageId }),
  localModels: () => native<MeasuredModel[]>("local_chat_models"),
  cancel: (jobId: string) => native<void>("file_chat_cancel", { jobId }),
  view: (chatId: string) => native<FileView>("file_chat_view", { chatId }),
  remove: (chatId: string, documentId: string) => native<FileView>("file_chat_remove", { chatId, documentId }),
  source: (chatId: string, citation: Citation) => native<SourcePage>("file_chat_source", { chatId, citation }),
  pick: (folder: boolean) => native<string[]>("file_chat_pick", { folder }),
  progress: (cb: (p: FileProgress) => void) => isTauri ? listen<FileProgress>("file-chat://progress", e => cb(e.payload)) : Promise.resolve(() => {}),
};

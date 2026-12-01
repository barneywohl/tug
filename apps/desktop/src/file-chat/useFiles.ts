import { useEffect, useRef, useState } from "react";
import { api } from "../lib/api";
import { fileApi, type FileBytes, type FileProgress, type FileSummary, type FileView } from "./api";
export type FileAttempt = {id: string; name: string; state: 'reading' | 'failed'; error?: string};
export type FileState = { attempts?: FileAttempt[]; installed: boolean; available: boolean; documents: FileSummary[]; warnings: string[]; error: string | null; progress: FileProgress | null };
export type AttachmentPreview = { url?: string; text?: string };
const initial: FileState = { installed: false, available: true, documents: [], attempts: [], warnings: [], error: null, progress: null };
const clipboardUnavailable = "Clipboard access was unavailable. Use your keyboard’s paste shortcut, or + to attach files.";
const clipboardFormats = [
  ["image/png", "pasted-image.png"], ["image/jpeg", "pasted-image.jpg"], ["image/webp", "pasted-image.webp"],
  ["application/pdf", "pasted-document.pdf"],
  ["application/vnd.openxmlformats-officedocument.wordprocessingml.document", "pasted-document.docx"],
  ["text/csv", "pasted-table.csv"], ["application/csv", "pasted-table.csv"],
  ["application/json", "pasted-code.json"], ["text/markdown", "pasted-text.md"],
  ["text/typescript", "pasted-code.ts"], ["application/typescript", "pasted-code.ts"], ["text/x-typescript", "pasted-code.ts"],
  ["text/javascript", "pasted-code.js"], ["application/javascript", "pasted-code.js"],
  ["text/x-python", "pasted-code.py"], ["text/x-rust", "pasted-code.rs"], ["text/x-shellscript", "pasted-code.sh"],
  ["text/plain", "pasted-text.txt"],
] as const;

async function readClipboardFiles(): Promise<File[]> {
  let items: ClipboardItem[];
  try {
    if (navigator.clipboard?.read) items = await navigator.clipboard.read();
    else if (navigator.clipboard?.readText) {
      const text = await navigator.clipboard.readText();
      items = text ? [{ types: ["text/plain"], getType: async () => new Blob([text], { type: "text/plain" }) } as unknown as ClipboardItem] : [];
    } else throw new Error(clipboardUnavailable);
  } catch { throw new Error(clipboardUnavailable); }
  if (items.length > 20) throw new Error("Paste up to 20 files at a time.");
  const files: File[] = [];
  for (const item of items) {
    // Clipboard items often expose the same content in several encodings.
    // Select one representation, preserving images and documents before text.
    const preferred = clipboardFormats.find(([type]) => item.types.includes(type));
    const type = preferred?.[0] ?? item.types.find(type => type.startsWith("text/"));
    if (!type) continue;
    let blob: Blob;
    try { blob = await item.getType(type); } catch { throw new Error(clipboardUnavailable); }
    const fallback = preferred?.[1] ?? "pasted-text.txt";
    const name = blob instanceof File && blob.name ? blob.name : files.length ? fallback.replace(/\./, `-${files.length + 1}.`) : fallback;
    files.push(new File([blob], name, { type }));
  }
  if (!files.length) throw new Error("No supported clipboard content. Copy a supported file, text or an image, or use + to attach files.");
  return files;
}
export function useFiles({ enabled, chatId, ensureChat, disabled, fixture }: {
  enabled: boolean; chatId: string | null; ensureChat: () => Promise<string>; disabled: boolean; fixture?: FileState;
}) {
  const [state, set] = useState<FileState>(initial);
  const job = useRef<{ id: string; chatId: string | null; cancelled: boolean } | null>(null);
  const viewedChat = useRef<string | null | undefined>(undefined);
  const revision = useRef(0);
  const lastChatId = useRef(chatId);
  const scope = useRef(chatId);
  // An import can bind its new backing chat before the parent publishes that chat ID.
  if (lastChatId.current !== chatId) {
    lastChatId.current = chatId;
    scope.current = chatId;
  }
  const alive = useRef(true);
  const retries = useRef(new Map<string, () => Promise<void>>());
  const previews = useRef<Record<string, AttachmentPreview>>({});
  const [, refreshPreviews] = useState(0);
  const clearPreviews = () => {
    Object.values(previews.current).forEach(preview => { if (preview.url) URL.revokeObjectURL(preview.url); });
    previews.current = {};
  };
  const attachRef = useRef<(paths: string[]) => void>(() => {});
  const shown = fixture ?? state;
  useEffect(() => {
    alive.current = true;
    return () => { alive.current = false; clearPreviews(); if (job.current) void fileApi.cancel(job.current.id).catch(() => {}); job.current = null; };
  }, []);
  useEffect(() => {
    if (!enabled || fixture) return;
    let current = true;
    void fileApi.status().then(status => { if (current) set(s => ({ ...s, installed: status.installed, available: status.available })); }).catch(e => { if (current) set(s => ({ ...s, available: false, error: String(e) })); });
    let offProgress: (() => void) | undefined; let offDrop: (() => void) | undefined;
    void fileApi.progress(progress => { if (current && job.current?.id === progress.jobId) set(s => ({ ...s, progress })); }).then(off => { if (current) offProgress = off; else off(); });
    void api.onFileDrop(paths => attachRef.current(paths)).then(off => { if (current) offDrop = off; else off(); }).catch(e => { if (current) error(e); });
    return () => { current = false; offProgress?.(); offDrop?.(); };
  }, [enabled, fixture]);
  useEffect(() => {
    if (!enabled || fixture) return;
    let current = true;
    if (job.current && job.current.chatId !== null && job.current.chatId !== chatId) { job.current.cancelled = true; void fileApi.cancel(job.current.id).catch(() => {}); job.current = null; }
    if (viewedChat.current === chatId) return;
    // Creating the backing chat must keep the import and its retries in this pane.
    if (viewedChat.current === null && chatId && job.current?.chatId === chatId) { viewedChat.current = chatId; return; }
    clearPreviews(); retries.current.clear();
    viewedChat.current = chatId;
    const readRevision = revision.current;
    set(s => ({ ...s, documents: [], attempts: [], warnings: [], error: null, progress: job.current ? s.progress : null }));
    if (chatId) void fileApi.view(chatId).then(v => { if (current && readRevision === revision.current) set(s => ({ ...s, ...v })); }).catch(e => { if (current) set(s => ({ ...s, error: String(e) })); });
    return () => { current = false; };
  }, [enabled, chatId, fixture]);
  function start(phase: FileProgress["phase"], name: string, id: string = crypto.randomUUID()) {
    revision.current++;
    const next = { id, chatId: scope.current, cancelled: false }; job.current = next;
    set(s => ({ ...s, error: null, warnings: [], progress: { jobId: id, phase, name, done: 0, total: 0 } }));
    return next;
  }
  function isCurrent(next: { id: string }) { return alive.current && job.current?.id === next.id; }
  function finish(id: string) { if (alive.current && job.current?.id === id) { job.current = null; set(s => ({ ...s, progress: null })); } }
  function error(e: unknown) { if (alive.current) set(s => ({ ...s, error: e instanceof Error ? e.message : String(e) })); }
  async function runImport(importFiles: (id: string, jobId: string) => Promise<FileView>) {
    if (!enabled || fixture || disabled || job.current) return;
    const next = start("starting", "Preparing files");
    try {
      const id = await ensureChat();
      if (scope.current !== null && scope.current !== id) return;
      next.chatId = id; scope.current = id;
      if (next.cancelled || !isCurrent(next)) return;
      const view = await importFiles(id, next.id);
      if (isCurrent(next)) { revision.current++; viewedChat.current = id; set(s => ({ ...s, ...view, warnings: next.cancelled ? [...view.warnings, "Files were ready before cancellation."] : view.warnings })); }
    } catch (e) { if (isCurrent(next)) { error(e); set(s => ({...s, attempts: s.attempts?.map(a => a.state === 'reading' ? {...a, state: 'failed', error: String(e)} : a)})); } }
    finally { finish(next.id); }
  }
  async function importEach(items: {name: string; run: (id: string, jobId: string) => Promise<FileView>; retry: () => Promise<void>}[]) {
    if (!enabled || fixture || disabled || job.current || !items.length) return;
    const attempts = items.map(item => ({id: crypto.randomUUID(), name: item.name, state: 'reading' as const}));
    attempts.forEach((a, i) => retries.current.set(a.id, items[i].retry));
    set(s => ({...s, attempts: [...(s.attempts ?? []), ...attempts]}));
    await runImport((id, jobId) => readItems(items, attempts, id, jobId));
  }
  type ImportItem = {name: string; run: (id: string, jobId: string) => Promise<FileView>; retry: () => Promise<void>};
  async function readItems(items: ImportItem[], attempts: FileAttempt[], id: string, jobId: string) {
      let latest: FileView = {documents: state.documents, warnings: []};
      for (const [i, item] of items.entries()) {
        const attempt = attempts[i];
        try {
          if (job.current?.cancelled || scope.current !== id) throw new Error('Reading cancelled. Retry this file.');
          const view = await item.run(id, jobId);
          if (!view.documents.some(d => d.name === item.name) && !view.documents.some(d => !latest.documents.some(old => old.id === d.id))) throw new Error(view.warnings.join(' ') || 'This file could not be read.');
          latest = view;
          if (scope.current === id && alive.current) {
            retries.current.delete(attempt.id);
            set(s => ({...s, ...view, attempts: s.attempts?.filter(a => a.id !== attempt.id)}));
          }
        } catch (e) {
          if (scope.current === id && alive.current) { error(e); set(s => ({...s, attempts: s.attempts?.map(a => a.id === attempt.id ? {...a, state: 'failed', error: e instanceof Error ? e.message : String(e)} : a)})); }
        }
      }
      return latest;
  }
  async function attach(paths: string[]) {
    await importEach(paths.map(path => ({name: path.split(/[\\/]/).pop() || path, run: (id: string, jobId: string) => fileApi.import(id, [path], jobId), retry: () => attach([path])})));
  }
  function checkBatch(files: File[]) {
    if (files.length > 20) throw new Error('Add up to 20 files at a time.');
    if (files.reduce((size, file) => size + file.size, 0) > 25 * 1024 * 1024) throw new Error('Paste up to 25 MB at a time. Use + for larger file collections.');
  }
  async function attachBlobs(files: File[]) {
    try { checkBatch(files); } catch (e) { error(e); return; }
    await importEach(files.map(file => ({name: file.name, run: (id: string, jobId: string) => importBlobs(id, jobId, [file], files.filter(f => f.name === file.name).length === 1), retry: () => attachBlobs([file])})));
  }
  async function importBlobs(id: string, jobId: string, files: File[], allowPreview = true) {
    const checkCurrent = () => {
      if (job.current?.id !== jobId || job.current.cancelled || !alive.current || scope.current !== id) throw new Error("Attachment paste cancelled.");
    };
    checkCurrent();
    if (files.length > 20) throw new Error("Add up to 20 files at a time.");
    if (files.reduce((size, file) => size + file.size, 0) > 25 * 1024 * 1024) throw new Error("Paste up to 25 MB at a time. Use + for larger file collections.");
    const contents: FileBytes[] = [];
    for (const file of files) {
      contents.push({ name: file.name, bytes: new Uint8Array(await file.arrayBuffer()) });
      checkCurrent();
    }
    const previousIds = new Set(state.documents.map(document => document.id));
    const view = await fileApi.importBytes(id, contents, jobId);
    if (job.current?.id !== jobId || job.current.cancelled || !alive.current || scope.current !== id) return view;
    // Only successful new imports get in-memory previews. URLs never leave the
    // current chat, enter persistence, or point at an arbitrary native path.
    const candidates = view.documents.filter(document => !previousIds.has(document.id));
    for (const file of allowPreview ? files : []) {
      // A native batch may skip duplicates. Filenames alone cannot identify
      // which same-named input produced a new document, so omit that preview.
      if (files.filter(input => input.name === file.name).length !== 1 || candidates.filter(document => document.name === file.name).length !== 1) continue;
      const index = candidates.findIndex(document => document.name === file.name);
      if (index < 0) continue;
      const document = candidates.splice(index, 1)[0];
      if (document.image && ["image/png", "image/jpeg", "image/webp"].includes(file.type) && URL.createObjectURL) {
        previews.current[document.id] = { url: URL.createObjectURL(file) };
      } else if (!document.image && /^(text\/|application\/(json|csv))/.test(file.type)) {
        const bytes = contents[files.indexOf(file)].bytes;
        previews.current[document.id] = { text: new TextDecoder().decode(bytes.slice(0, 4000)) };
      }
    }
    refreshPreviews(version => version + 1);
    return view;
  }
  attachRef.current = paths => { void attach(paths); };
  return {
    state: shown,
    previews: previews.current,
    busy: !!shown.progress,
    attach,
    attachBlobs,
    dismiss(attemptId: string) {
      if (job.current || disabled) return;
      retries.current.delete(attemptId);
      set(s => ({...s, attempts: s.attempts?.filter(a => a.id !== attemptId)}));
    },
    async retry(attemptId: string) {
      if (job.current || disabled) return;
      const retry = retries.current.get(attemptId); if (!retry) return;
      retries.current.delete(attemptId);
      set(s => ({...s, attempts: s.attempts?.filter(a => a.id !== attemptId)}));
      await retry();
    },
    async paste() {
      if (!enabled || fixture || disabled || job.current) return;
      // Start clipboard access within the click gesture, then immediately bind
      // its result to a cancellable job. A chat switch cannot retarget it.
      const pending = readClipboardFiles().then(files => ({ ok: true as const, files }), error => ({ ok: false as const, error }));
      await runImport(async (id, jobId) => {
        const result = await pending;
        if (!result.ok) throw result.error;
        if (job.current?.id !== jobId || job.current.cancelled || !alive.current || scope.current !== id) throw new Error('Attachment paste cancelled.');
        checkBatch(result.files);
        const items = result.files.map(file => ({name: file.name, run: (id: string, jobId: string) => importBlobs(id, jobId, [file], result.files.filter(f => f.name === file.name).length === 1), retry: () => attachBlobs([file])}));
        const attempts = items.map(item => ({id: crypto.randomUUID(), name: item.name, state: 'reading' as const}));
        attempts.forEach((a, i) => retries.current.set(a.id, items[i].retry));
        set(s => ({...s, attempts: [...(s.attempts ?? []), ...attempts]}));
        return readItems(items, attempts, id, jobId);
      });
    },
    async pick(folder = false) {
      try {
        const paths = await fileApi.pick(folder);
        await attach(paths);
        return paths.length > 0;
      } catch (e) { error(e); return false; }
    },
    async install() {
      if (job.current || fixture) return;
      const next = start("starting", "Connecting to Hugging Bay");
      try { await fileApi.install(next.id); if (isCurrent(next)) set(s => ({ ...s, installed: true })); }
      catch (e) { if (isCurrent(next)) error(e); }
      finally { finish(next.id); }
    },
    cancel() { if (job.current) { job.current.cancelled = true; void fileApi.cancel(job.current.id).catch(error); } },
    async remove(documentId: string) {
      if (!scope.current || job.current || fixture) return;
      const next = start("remove", "Removing file");
      try { const view = await fileApi.remove(scope.current, documentId); if (isCurrent(next)) {
        const preview = previews.current[documentId];
        if (preview?.url) URL.revokeObjectURL(preview.url);
        delete previews.current[documentId];
        set(s => ({ ...s, ...view }));
      } }
      catch (e) { if (isCurrent(next)) error(e); }
      finally { finish(next.id); }
    },
    beginSearch(id: string) { if (enabled && !fixture) start("search", "Finding relevant passages", id); },
    endSearch: finish,
    reportError: error,
  };
}

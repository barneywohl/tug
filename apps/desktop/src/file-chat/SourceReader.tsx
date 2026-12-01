import { useEffect, useRef, useState } from "react";
import { fileApi, type Citation, type SourcePage } from "./api";
import "./files.css";
export function SourceReader({ chatId, citation, onClose, fixture }: { chatId: string; citation: Citation; onClose: () => void; fixture?: SourcePage }) {
  const ref = useRef<HTMLDialogElement>(null);
  const [page, setPage] = useState<SourcePage | null>(fixture ?? null);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    const previous = document.activeElement as HTMLElement | null;
    const dialog = ref.current; dialog?.showModal();
    return () => { dialog?.close(); previous?.focus(); };
  }, []);
  useEffect(() => {
    if (fixture) return;
    let current = true;
    void fileApi.source(chatId, citation).then(p => { if (current) setPage(p); }).catch(e => { if (current) setError(String(e)); });
    return () => { current = false; };
  }, [chatId, citation, fixture]);
  useEffect(() => { if (page) ref.current?.querySelector("mark")?.scrollIntoView({ block: "center" }); }, [page]);
  // Rust offsets are UTF-8 byte positions; JS string indices are UTF-16.
  const slice = (start: number, end?: number) => page ? new TextDecoder().decode(new TextEncoder().encode(page.text).slice(start, end)) : "";
  return <dialog className="source-reader" ref={ref} aria-labelledby="source-title" onCancel={e => { e.preventDefault(); onClose(); }}>
    <header><div><h2 id="source-title">{page?.name ?? citation.name}</h2><p>{page?.location ?? citation.location} · Source [{citation.number}]</p></div><button className="btn-sm" onClick={onClose} autoFocus>Close</button></header>
    <p className="source-note">Extracted text saved locally when you added this file. The cited passage is highlighted.</p>
    <div className="source-page" tabIndex={0}>{page ? <pre>{slice(0, page.start)}<mark>{slice(page.start, page.end)}</mark>{slice(page.end)}</pre> : error ? <p role="alert">{error}</p> : <p role="status">Opening source…</p>}</div>
  </dialog>;
}

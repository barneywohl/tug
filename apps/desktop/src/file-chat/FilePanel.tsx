import { useEffect, useId, useLayoutEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import type { useFiles } from "./useFiles";
import { ComponentIcon } from "../components/ComponentIcon";
import "./files.css";
export const PRIVACY_LINE = "Files stay on this computer.";
export function attachmentSize(bytes?: number): string {
  if (bytes === undefined) return "Size unavailable";
  return bytes < 1024 ? `${bytes} B` : bytes < 1024 ** 2 ? `${(bytes / 1024).toFixed(1)} KB` : `${(bytes / 1024 ** 2).toFixed(1)} MB`;
}
export function AttachmentMenu({ files, disabled, shared, inline = false }: {
  files: ReturnType<typeof useFiles>; disabled: boolean; shared: boolean; inline?: boolean;
}) {
  const [menuOpen, setMenuOpen] = useState(false);
  const [menuPosition, setMenuPosition] = useState({ left: 0, top: 0 });
  const menuId = useId();
  const trigger = useRef<HTMLButtonElement>(null);
  const menu = useRef<HTMLDivElement>(null);
  const initialItem = useRef(0);
  const unavailable = disabled || shared || files.busy;
  const closeMenu = (restoreFocus = false) => {
    setMenuOpen(false);
    if (restoreFocus) trigger.current?.focus();
  };
  useLayoutEffect(() => {
    if (!menuOpen) return;
    const anchor = trigger.current?.getBoundingClientRect();
    const height = menu.current?.getBoundingClientRect().height ?? 88;
    const width = menu.current?.getBoundingClientRect().width ?? 180;
    if (anchor) setMenuPosition({ left: Math.max(8, Math.min(anchor.left, window.innerWidth - width - 8)), top: anchor.top >= height + 8 ? anchor.top - height - 6 : Math.max(8, Math.min(anchor.bottom + 6, window.innerHeight - height - 8)) });
  }, [menuOpen]);
  useEffect(() => {
    if (!menuOpen) return;
    if (unavailable) { setMenuOpen(false); return; }
    const items = menu.current?.querySelectorAll<HTMLButtonElement>('[role="menuitem"]');
    items?.[initialItem.current]?.focus();
    const outside = (event: PointerEvent) => {
      if (!menu.current?.contains(event.target as Node) && !trigger.current?.contains(event.target as Node)) setMenuOpen(false);
    };
    const reposition = () => setMenuOpen(false);
    document.addEventListener("pointerdown", outside);
    window.addEventListener("resize", reposition);
    document.addEventListener("scroll", reposition, true);
    return () => { document.removeEventListener("pointerdown", outside); window.removeEventListener("resize", reposition); document.removeEventListener("scroll", reposition, true); };
  }, [menuOpen, unavailable]);
  return (
    <div className="attachment-add" onBlur={event => { if (!event.currentTarget.contains(event.relatedTarget as Node | null) && !menu.current?.contains(event.relatedTarget as Node | null)) closeMenu(); }}>
        <button ref={trigger} type="button" className={inline ? "chrome-icon-button attachment-plus" : "btn-sm attachment-plus"} aria-label="Add attachment" aria-controls={menuId} aria-expanded={menuOpen} aria-haspopup="menu" disabled={unavailable}
          onClick={() => { initialItem.current = 0; setMenuOpen(v => !v); }}
          onKeyDown={event => {
            if (event.key === "ArrowDown" || event.key === "ArrowUp") {
              event.preventDefault(); initialItem.current = event.key === "ArrowUp" ? (inline ? 2 : 1) : 0; setMenuOpen(true);
            }
          }}><ComponentIcon name={inline ? "attach" : "plus"}/></button>
        {menuOpen ? createPortal(<div ref={menu} id={menuId} className="attachment-menu attachment-menu-floating" role="menu" aria-label="Add attachment" style={{ left: menuPosition.left, top: menuPosition.top }}
          onBlur={event => { if (!event.currentTarget.contains(event.relatedTarget as Node | null) && !trigger.current?.contains(event.relatedTarget as Node | null)) closeMenu(); }}
          onKeyDown={event => {
            if (event.key === "Escape") { event.preventDefault(); event.stopPropagation(); closeMenu(true); return; }
            if (event.key === "Tab") { closeMenu(true); return; }
            const items = Array.from(menu.current?.querySelectorAll<HTMLButtonElement>('[role="menuitem"]') || []);
            const current = items.indexOf(document.activeElement as HTMLButtonElement);
            const next = event.key === "Home" ? 0 : event.key === "End" ? items.length - 1 : event.key === "ArrowDown" ? (current + 1) % items.length : event.key === "ArrowUp" ? (current - 1 + items.length) % items.length : null;
            if (next !== null) { event.preventDefault(); items[next]?.focus(); }
          }}>
          <button type="button" role="menuitem" tabIndex={-1} onClick={() => { closeMenu(true); void files.pick(); }}>Add files</button>
          <button type="button" role="menuitem" tabIndex={-1} onClick={() => { closeMenu(true); void files.pick(true); }}>Add folder</button>
          {inline ? <button type="button" role="menuitem" tabIndex={-1} onClick={() => { closeMenu(true); void files.paste(); }}>Paste text as file</button> : null}
        </div>, document.body) : null}
      </div>
  );
}

export function FilePanel({ files, disabled, shared, onMention, composer = false, context }: {
  files: ReturnType<typeof useFiles>; disabled: boolean; shared: boolean; onMention?: (name: string) => void; composer?: boolean; context?: {model: string; includedIds: string[]; vision: boolean};
}) {
  const { state: s } = files;
  const progress = s.progress;
  const unavailable = disabled || shared || files.busy;
  const phase = { remove: "Removing file", scan: "Reading file list", extract: "Extracting text", embed: "Indexing passages", download: "Downloading file search model", verify: "Checking SHA-256", search: "Finding relevant passages", starting: progress?.name ?? "Preparing files" };
  if (composer && !s.documents.length && !progress && !shared && !s.warnings.length && !s.error) return null;
  return <section className={composer ? "file-panel file-panel--composer" : "file-panel"} aria-label="Chat attachments">
    {!composer ? <div className="attachment-toolbar">
      <AttachmentMenu files={files} disabled={disabled} shared={shared}/>
      <button type="button" className="btn-sm" disabled={unavailable} onClick={() => void files.paste()}>Paste</button>
      <span className="attachment-drop-hint">Drop files or folders · @ to reference</span>
    </div> : null}
    {progress ? <div className="file-progress" role="status" aria-live="polite">
      <div><strong>{phase[progress.phase]}</strong><span className="file-progress-name">{progress.name}</span>
        {progress.total > 0 ? <><progress max={progress.total} value={progress.done} aria-label={phase[progress.phase]} /><span className="file-count">{progress.phase === "download" ? `${(progress.done / 1e6).toFixed(1)} / ${(progress.total / 1e6).toFixed(1)} MB` : `${progress.done} / ${progress.total}`}</span></> : null}
      </div>{progress.phase !== "remove" ? <button className="btn-sm" onClick={files.cancel}>Cancel</button> : null}
    </div> : null}
    {context && s.documents.length > 0 && <><p className="file-context-destination"><strong>{context.model} · This computer</strong></p><details className="file-limits"><summary>Next request context</summary>
      <p>Text is extracted and searched on this computer. Relevant passages from included files go to this model. Connected accounts do not receive these files. Reference a filename to include only matching files.</p>
    </details></>}
    {s.documents.length ? <ul className="attachment-chips" aria-label="Attached files">{s.documents.map(d => <li key={d.id}>
      <div className="attachment-chip-main">
      <button type="button" className="attachment-reference" title={`Reference ${d.name}`} onClick={() => onMention?.(d.name)} disabled={disabled || !onMention}>
        <span className="attachment-icon"><ComponentIcon name={d.image ? "image" : /^(csv|tsv|xlsx?)$/i.test(d.kind) ? "table" : /^(py|rs|ts|tsx|js|jsx|json|sh|css|html)$/i.test(d.kind) ? "code" : "file"}/></span>
        <span className="attachment-copy"><span className="file-name">{d.name}</span>
        <small>{attachmentSize(d.sizeBytes)} · {d.tokenEstimate === undefined ? "tokens unavailable" : `~${d.tokenEstimate.toLocaleString()} tokens`}{d.image ? " · image" : ""}</small>
        </span>
      </button>
      <button type="button" className="attachment-remove" aria-label={`Remove ${d.name}`} title={`Remove ${d.name}`} disabled={unavailable} onClick={() => void files.remove(d.id)}><ComponentIcon name="close"/></button>
      </div>
      {context && <p className="file-context-status">{!context.includedIds.includes(d.id) ? 'Stored here. Not included in the next request.' : d.image && !context.vision ? 'Not sent. Choose a vision model to include this image.' : 'Included in the next request.'}</p>}
      {files.previews?.[d.id] ? <details className="attachment-preview"><summary>Preview {d.image ? "image" : "text"}</summary>{files.previews[d.id].url ? <img src={files.previews[d.id].url} alt={d.name}/> : <pre>{files.previews[d.id].text}</pre>}</details> : null}
    </li>)}</ul> : null}
    <details className="file-limits"><summary>Supported files and limits</summary>
      <p>Text, code, CSV, Markdown, PDF, Word (.docx), PNG, JPEG and WebP. Folder imports scan supported files. Up to 20 files, 25 MB each and 200 PDF pages. Images: up to 8 MB each and 16 MB per chat. Links are skipped. Save older .doc files as .docx first.</p>
      <p>Text is extracted and searched locally. Large documents use relevant passages that fit the model’s context. Scanned PDFs need OCR first. Images require a vision model. Click a file or type @ to focus a question on it.</p>
      <p>{PRIVACY_LINE}</p>
    </details>
    {shared ? <p role="alert" className="file-error">Stop computer sharing and load a model on this computer to use files.</p> : null}
    {s.warnings.map((w, i) => <p className="file-notice" role="status" key={i}>{w}</p>)}
    {s.error ? <p className="file-error" role="alert">{s.error}</p> : null}
  </section>;
}

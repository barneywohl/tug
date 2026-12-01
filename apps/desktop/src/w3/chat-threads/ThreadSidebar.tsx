import { memo, useId, useLayoutEffect, useMemo, useRef, useState } from "react";
import { friendlyModelName } from "../../lib/friendly-name";
import { uxPolishOn } from "../../ux-polish/flag";
import type { Chat } from "../../lib/api";
import { filterThreads, threadTitle } from "./threads";
import { useCommittedCallback } from "../../lib/use-committed-callback";
import { ComponentIcon } from "../../components/ComponentIcon";

export const ThreadSidebar = memo(function ThreadSidebar({
  threads,
  activeId,
  onSelect,
  onNew,
  onRename,
  onDelete,
  disabled = false,
}: {
  threads: Chat[];
  activeId: string | null;
  onSelect: (chat: Chat) => void;
  onNew: () => void;
  onRename: (chatId: string, title: string) => void;
  onDelete: (chatId: string) => void;
  disabled?: boolean;
}) {
  const [query, setQuery] = useState("");
  const [collapsed, setCollapsed] = useState(() => typeof window.matchMedia === "function" && window.matchMedia("(max-width: 960px)").matches);
  const [width, setWidth] = useState(() => {
    try { const saved = Number(localStorage.getItem("hb:chat-history:width")); return Number.isFinite(saved) && saved >= 224 && saved <= 320 ? saved : 248; } catch { return 248; }
  });
  const [resizing, setResizing] = useState(false);
  const sidebar = useRef<HTMLElement>(null);
  const toggle = useRef<HTMLButtonElement>(null);
  const drag = useRef<{ x: number; width: number } | null>(null);
  const bodyId = useId();
  useLayoutEffect(() => {
    const chat = sidebar.current?.closest<HTMLElement>(".chat");
    const previous = chat?.style.getPropertyValue("--chrome-history-width") ?? "";
    chat?.style.setProperty("--chrome-history-width", `${collapsed ? 52 : width}px`);
    chat?.toggleAttribute("data-history-resizing", resizing);
    return () => {
      if (previous) chat?.style.setProperty("--chrome-history-width", previous); else chat?.style.removeProperty("--chrome-history-width");
      chat?.removeAttribute("data-history-resizing");
    };
  }, [collapsed, width, resizing]);
  function resize(next: number) {
    const bounded = Math.max(224, Math.min(320, next));
    setWidth(bounded);
    try { localStorage.setItem("hb:chat-history:width", String(bounded)); } catch { /* Keep resizing in this window. */ }
  }
  function collapse() { drag.current = null; setResizing(false); setCollapsed(true); toggle.current?.focus(); }
  const [renamingId, setRenamingId] = useState<string | null>(null);
  const [renameDraft, setRenameDraft] = useState("");
  const visible = useMemo(() => filterThreads(threads, query), [threads, query]);

  function startRename(chat: Chat) {
    setRenamingId(chat.id);
    setRenameDraft(chat.title?.trim() || threadTitle(chat));
  }

  function commitRename() {
    if (!renamingId) return;
    onRename(renamingId, renameDraft);
    setRenamingId(null);
    setRenameDraft("");
  }
  const select = useCommittedCallback((id: string) => { const chat = threads.find(row => row.id === id); if (chat) onSelect(chat); });
  const rename = useCommittedCallback((id: string) => { const chat = threads.find(row => row.id === id); if (chat) startRename(chat); });
  const remove = useCommittedCallback(onDelete);
  const commit = useCommittedCallback(commitRename);
  const cancel = useCommittedCallback(() => { setRenamingId(null); setRenameDraft(""); });

  return (
    <aside ref={sidebar} className="chat-threads-sidebar" aria-label="Conversation history" data-collapsed={collapsed} data-resizing={resizing || undefined} onKeyDown={event => { if (event.key === "Escape" && !collapsed && !renamingId) { event.preventDefault(); event.stopPropagation(); collapse(); } }}>
      <div className="chat-threads-heading">
        <div className="chat-threads-heading-copy"><h2>Chats</h2><span>{threads.length} {threads.length === 1 ? "conversation" : "conversations"}</span></div>
        <button ref={toggle} type="button" className="chrome-icon-button" aria-label={collapsed ? "Show chat history" : "Hide chat history"} aria-controls={bodyId} aria-expanded={!collapsed} title={collapsed ? "Show chat history" : "Close chat history"} onClick={() => collapsed ? setCollapsed(false) : collapse()}><ComponentIcon name={collapsed ? "panel" : "close"}/></button>
      </div>
      <div id={bodyId} className="chat-threads-body" hidden={collapsed}>
      <button type="button" className="chat-threads-new" onClick={onNew} disabled={disabled}>
        <ComponentIcon name="plus"/> New chat
      </button>
      <label className="chat-threads-search">
        <ComponentIcon name="search"/><span className="sr-only">Search chats</span>
        <input
          type="search"
          value={query}
          placeholder="Search chats"
          onChange={(e) => setQuery(e.target.value)}
          aria-label="Search chats"
        />
      </label>
      <ul className="chat-threads-list">
        {visible.map((c) => (
          <ThreadRow key={c.id} id={c.id} title={threadTitle(c)} modelName={uxPolishOn() ? friendlyModelName(c.modelName) || c.modelName : c.modelName} active={c.id === activeId} renaming={renamingId === c.id} draft={renamingId === c.id ? renameDraft : ""} disabled={disabled} onSelect={select} onRename={rename} onDelete={remove} onDraft={setRenameDraft} onCommit={commit} onCancel={cancel}/>
        ))}
      </ul>
      {visible.length === 0 ? <p className="quiet chat-threads-empty">{query ? "No chats match your search." : "Your chats will appear here."}</p> : null}
      </div>
      {!collapsed ? <div className="chat-threads-resize" role="separator" tabIndex={0} aria-label="Chat history width" aria-orientation="vertical" aria-valuemin={224} aria-valuemax={320} aria-valuenow={width} title="Drag to resize. Use arrow keys or double-click to reset."
        onDoubleClick={() => resize(248)}
        onKeyDown={event => {
          const next = event.key === "ArrowLeft" ? width - 16 : event.key === "ArrowRight" ? width + 16 : event.key === "Home" ? 224 : event.key === "End" ? 320 : null;
          if (next !== null) { event.preventDefault(); resize(next); }
        }}
        onPointerDown={event => { if (event.button !== 0) return; event.preventDefault(); event.currentTarget.focus(); event.currentTarget.setPointerCapture(event.pointerId); drag.current = { x: event.clientX, width }; setResizing(true); }}
        onPointerMove={event => { if (drag.current) resize(drag.current.width + event.clientX - drag.current.x); }}
        onPointerUp={event => { drag.current = null; setResizing(false); if (event.currentTarget.hasPointerCapture(event.pointerId)) event.currentTarget.releasePointerCapture(event.pointerId); }}
        onPointerCancel={() => { drag.current = null; setResizing(false); }}
        onLostPointerCapture={() => { drag.current = null; setResizing(false); }}
      /> : null}
    </aside>
  );
});

const ThreadRow = memo(function ThreadRow({ id, title, modelName, active, renaming, draft, disabled, onSelect, onRename, onDelete, onDraft, onCommit, onCancel }: {
  id: string; title: string; modelName: string; active: boolean; renaming: boolean; draft: string; disabled: boolean;
  onSelect: (id: string) => void; onRename: (id: string) => void; onDelete: (id: string) => void;
  onDraft: (text: string) => void; onCommit: () => void; onCancel: () => void;
}) {
  return <li className={active ? "chat-threads-row on" : "chat-threads-row"}>
    {renaming ? <input className="chat-threads-rename" value={draft} maxLength={120} aria-label="Chat name" autoFocus disabled={disabled} onChange={event => onDraft(event.target.value)} onKeyDown={event => { if (event.key === "Enter") onCommit(); if (event.key === "Escape") onCancel(); }} onBlur={onCommit}/>
      : <><button type="button" className="chat-threads-item" onClick={() => onSelect(id)} aria-current={active ? "true" : undefined} title={title} disabled={disabled}>{title}<small className="chat-thread-model">{modelName}</small></button><div className="chat-threads-row-actions"><button type="button" className="link" aria-label={`Rename ${title}`} disabled={disabled} title="Rename chat" onClick={() => onRename(id)}><ComponentIcon name="edit"/></button><button type="button" className="link" aria-label={`Delete ${title}`} disabled={disabled} title="Delete chat" onClick={() => onDelete(id)}><ComponentIcon name="trash"/></button></div></>}
  </li>;
});

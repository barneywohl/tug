import { useEffect, useState } from "react";
import { tools024, error024, type PresetFile } from "../../lib/desktop024";

export function PromptPresets({ chatId, value, disabled, onSave }: {
  chatId: string; value: string; disabled: boolean; onSave: (chatId: string, text: string) => Promise<void>;
}) {
  const [open, setOpen] = useState(false);
  const [draft, setDraft] = useState(value);
  const [file, setFile] = useState<PresetFile>({ version: 1, presets: [] });
  const [selected, setSelected] = useState("");
  const [name, setName] = useState("");
  const [json, setJson] = useState("");
  const [importing, setImporting] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  useEffect(() => { setDraft(value); }, [value, chatId]);
  useEffect(() => { let alive = true; void tools024.presets().then(f => { if (alive) setFile(f); }).catch(e => { if (alive) setError(error024(e)); }); return () => { alive = false; }; }, []);
  async function action(work: () => Promise<void>) {
    if (busy || disabled) return;
    setBusy(true); setError(null); setNotice(null);
    try { await work(); } catch (e) { setError(error024(e)); } finally { setBusy(false); }
  }
  const locked = disabled || busy;
  return <section className="chat-threads-system prompt-presets" aria-label="Instructions for this chat">
    <button className="link" aria-expanded={open} onClick={() => setOpen(v => !v)}>System prompt & presets</button>
    {open && <div className="chat-threads-system-body">
      <p className="quiet" id="preset-scope">Instructions for this chat only. Saved changes apply to future replies. Other chats keep their instructions.</p>
      <label htmlFor="prompt-preset">Saved preset</label>
      <select id="prompt-preset" value={selected} disabled={locked} onChange={e => { const name = e.target.value; setSelected(name); const p = file.presets.find(p => p.name === name); if (p) { setDraft(p.systemPrompt); setNotice("Preset preview. Save to this chat to use it."); } }}>
        <option value="">Choose a preset…</option>{file.presets.map(p => <option key={p.name} value={p.name}>{p.name}</option>)}
      </select>
      <label htmlFor="thread-instructions">System prompt</label>
      <textarea id="thread-instructions" className="chat-threads-system-input" rows={3} aria-describedby="preset-scope" value={draft} maxLength={32768} disabled={locked} onChange={e => setDraft(e.target.value)} placeholder="Instructions for this chat only" />
      <p className="quiet" data-testid="prompt-draft-status">{draft === value ? value.trim() ? "Instructions saved to this chat." : "No extra instructions saved to this chat." : selected ? `Previewing ${selected}. Save instructions to this chat to apply.` : "Draft instructions. Save to apply them to this chat."}</p>
      <div className="actions"><button className="btn sm" aria-busy={busy} disabled={locked || draft === value} onClick={() => void action(async () => { await onSave(chatId, draft); setNotice("Instructions saved to this chat."); })}>Save instructions to this chat</button>
        <button className="btn-quiet" disabled={locked} onClick={() => { setDraft(""); setSelected(""); setNotice("Instructions cleared in the editor. Save to this chat to apply."); }}>Clear instructions</button></div>
      <details><summary>Manage presets</summary>
        <p className="quiet">Save instructions for reuse. Importing adds presets; choose one above to use it. Export contains preset names and instructions.</p>
        <label htmlFor="preset-name">New preset name</label><input id="preset-name" value={name} maxLength={80} disabled={locked} onChange={e => setName(e.target.value)} />
        <div className="actions"><button className="qbtn" disabled={locked || !name.trim() || !draft.trim()} onClick={() => void action(async () => { setFile(await tools024.importPresets(JSON.stringify({ version: 1, presets: [{ name, systemPrompt: draft }] }))); setName(""); setNotice("Preset saved. Other chats keep their instructions."); })}>Save as new preset</button>
          <button className="qbtn" disabled={locked || !selected} onClick={() => void action(async () => { setFile(await tools024.deletePreset(selected)); setSelected(""); setNotice("Saved preset removed. Chat instructions are kept."); })}>Remove saved preset</button></div>
        <div className="actions"><button className="qbtn" disabled={locked} onClick={() => { setImporting(v => !v); setError(null); }}>Import JSON…</button>
          <button className="qbtn" disabled={locked || !file.presets.length} onClick={() => void action(async () => { const path = await tools024.exportPresets(); if (path) setNotice("Preset JSON exported."); })}>Export JSON…</button></div>
        {importing && <div className="preset-import"><p className="quiet">Only version, presets, name and systemPrompt fields are supported. Existing names are kept; rename duplicates before importing.</p>
          <button className="qbtn" disabled={locked} onClick={() => void action(async () => { const picked = await tools024.pickPresets(); if (picked !== null) setJson(picked); })}>Choose JSON file…</button>
          <label htmlFor="preset-json">Review or paste JSON</label><textarea id="preset-json" rows={4} value={json} maxLength={1048576} disabled={locked} onChange={e => setJson(e.target.value)} placeholder={'{"version":1,"presets":[{"name":"Brief","systemPrompt":"Be concise."}]}'} />
          <button className="qbtn" disabled={locked || !json.trim()} onClick={() => void action(async () => { const next = await tools024.importPresets(json); setFile(next); setJson(""); setImporting(false); setNotice("Presets imported. Choose a preset to preview its instructions."); })}>Add presets</button>
        </div>}
      </details>
      {error && <p role="alert">{error}</p>}{notice && <p role="status">{notice}</p>}
    </div>}
  </section>;
}

import { useEffect, useState } from "react";

export function SystemPromptEditor({
  chatId,
  value,
  disabled,
  onSave,
}: {
  chatId: string;
  value: string;
  disabled: boolean;
  onSave: (chatId: string, text: string) => Promise<void>;
}) {
  const [open, setOpen] = useState(false);
  const [draft, setDraft] = useState(value);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    setDraft(value);
  }, [value, chatId]);

  const save = async () => {
    setSaving(true); setError(null);
    try {
      await onSave(chatId, draft);
    } catch (e) { setError(String(e)); } finally {
      setSaving(false);
    }
  };

  return (
    <div className="chat-threads-system">
      <button type="button" className="link" aria-expanded={open} onClick={() => setOpen((v) => !v)} disabled={disabled}>
        {open ? "Hide instructions" : "Instructions"}
      </button>
      {open ? (
        <div className="chat-threads-system-body">
          <textarea
            className="chat-threads-system-input"
            rows={3}
            aria-label="Instructions"
            value={draft}
            disabled={disabled || saving}
            placeholder="Instructions for this chat only"
            onChange={(e) => setDraft(e.target.value)}
            onBlur={() => {
              if (draft !== value) void save();
            }}
          />
          {error && <p role="alert">{error}</p>}
          <p className="quiet">Saved with this chat. Sent to the model on each reply.</p>
        </div>
      ) : null}
    </div>
  );
}

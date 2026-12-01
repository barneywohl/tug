export const CHAT_QUICK_PRESETS = [
  {
    name: "Explain simply",
    systemPrompt: "Explain in plain language. Use short sentences and everyday words.",
  },
  {
    name: "Summarize",
    systemPrompt: "Summarize the key points clearly. Use short paragraphs or bullets.",
  },
  {
    name: "Help me write",
    systemPrompt: "Help me write clear, natural text. Ask a brief question if you need more context.",
  },
] as const;

export function ChatQuickPresets({
  disabled,
  onPick,
}: {
  disabled: boolean;
  onPick: (systemPrompt: string, label: string) => void;
}) {
  return (
    <div className="chat-quick-presets" role="group" aria-label="Quick instructions">
      <p className="quiet">Quick instructions for this chat:</p>
      <div className="actions">
        {CHAT_QUICK_PRESETS.map((p) => (
          <button key={p.name} type="button" className="link" disabled={disabled} onClick={() => onPick(p.systemPrompt, p.name)}>
            {p.name}
          </button>
        ))}
      </div>
    </div>
  );
}

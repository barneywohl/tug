import type { Generation } from "../chatMachine";
import { uxPolishOn } from "../../ux-polish/flag";
import { friendlyModelName } from "../../lib/friendly-name";
import { genTokensPerSec } from "../chatMachine";
import { W3 } from "../../lib/locks-w3w4";

export function ThreadHeader({
  modelName,
  deviceReady,
  tokensPerSec,
  onOpenSwitcher,
  onExport,
  canExport,
  switcherDisabled = false,
}: {
  modelName: string | null;
  deviceReady: boolean;
  tokensPerSec: number | null;
  onOpenSwitcher: () => void;
  onExport: () => void;
  canExport: boolean;
  switcherDisabled?: boolean;
}) {
  return (
    <header className="chat-threads-header">
      <button
        type="button"
        className="chip"
        onClick={onOpenSwitcher}
        aria-haspopup="dialog"
        title={modelName ?? undefined}
        disabled={switcherDisabled}
      >
        {deviceReady && modelName ? (
          <>
            <span className="dot-on">●</span> {W3.L14(uxPolishOn() ? friendlyModelName(modelName) : modelName).slice(2)}
          </>
        ) : (
          <span className="hollow">{W3.NEW04_INDICATOR}</span>
        )}
      </button>
      {tokensPerSec !== null ? (
        <span className="chat-threads-rate" aria-live="polite">
          about {Math.max(1, Math.round(tokensPerSec * 0.75))} words a second
        </span>
      ) : null}
      {canExport ? (
        <button type="button" className="link chat-threads-export" onClick={onExport}>
          Export Markdown
        </button>
      ) : null}
    </header>
  );
}

export function headerTokensPerSec(gen: Generation | null, now: number): number | null {
  if (!gen) return null;
  return genTokensPerSec(gen, now);
}

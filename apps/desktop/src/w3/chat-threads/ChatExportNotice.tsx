import { useState } from "react";
import { chatExportMessage, type ChatExportResult } from "./exportChat";

function RevealExport({ revealId }: { revealId: string }) {
  const [state, setState] = useState<"ready" | "opening" | "failed">("ready");

  async function reveal() {
    setState("opening");
    try {
      const { invoke } = await import("@tauri-apps/api/core");
      await invoke("reveal_saved_export", { revealId });
      setState("ready");
    } catch {
      setState("failed");
    }
  }

  return <>{" "}
    <button type="button" className="inline-link" onClick={() => void reveal()} disabled={state === "opening"}>
      Show in folder
    </button>
    {state === "failed" && " Could not open the export folder. The file was saved."}
  </>;
}

export function ChatExportNotice({ notice }: { notice: string | ChatExportResult }) {
  if (typeof notice === "string") return <>{notice}</>;
  return <>
    {chatExportMessage(notice)}
    {notice.kind === "saved" && notice.revealId && <RevealExport key={notice.revealId} revealId={notice.revealId} />}
  </>;
}

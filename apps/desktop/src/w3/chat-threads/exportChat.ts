import { redactCredentialFields } from "../../conductor/guard";
import type { Chat } from "../../lib/api";
import { splitReasoning } from "../reasoning";
import { saveFile, type SaveResult } from "../../lib/save-file";

/** Save thread text via a download link (no server write). */
export function downloadChatExport(filename: string, body: string, mime = "text/markdown;charset=utf-8"): void {
  const blob = new Blob([body], { type: mime });
  const url = URL.createObjectURL(blob);
  const a = document.createElement("a");
  a.href = url;
  a.download = filename;
  a.rel = "noopener";
  document.body.appendChild(a);
  a.click();
  a.remove();
  setTimeout(() => URL.revokeObjectURL(url), 1000);
}

export type ChatExportResult = SaveResult;

/**
 * Tug 0.2.116 (C-export): the desktop webview (WebKitGTK on Linux) ignores anchor downloads, so Export did nothing.
 * In the app, save through the native save dialog; in a plain browser, fall back to the download link.
 * Runs only when the user clicks Export.
 */
export function saveChatExport(filename: string, body: string): Promise<ChatExportResult> {
  return saveFile({ fileName: filename, title: "Export chat", filter: { name: "Markdown", extensions: ["md"] }, text: body, mime: "text/markdown;charset=utf-8", offerReveal: true });
}

/** One plain line for what Export did. */
export function chatExportMessage(r: ChatExportResult): string {
  if (r.kind === "saved") return `Chat exported to ${r.path}`;
  if (r.kind === "downloaded") return `Chat exported as ${r.filename} to your downloads.`;
  if (r.kind === "cancelled") return "Export canceled. No file was saved.";
  return `Export failed. ${r.reason.trim() || "Try again."}`;
}

export function exportFilename(chatId: string): string {
  const safe = chatId.replace(/[^a-zA-Z0-9_-]+/g, "-").slice(0, 40);
  return `hugging-bay-chat-${safe}.md`;
}

/** Plain Markdown export for sharing or archiving a thread. */
export function chatToMarkdown(chat: Chat): string {
  chat = redactCredentialFields(chat);
  const heading = chat.title?.trim() || chat.modelName;
  const lines: string[] = [
    `# ${heading}`,
    "",
    `Model: ${chat.modelName}`,
    `Exported: ${new Date().toISOString()}`,
    "",
  ];
  if (chat.systemPrompt?.trim()) {
    lines.push("## Instructions", "", chat.systemPrompt.trim(), "");
  }
  lines.push("## Messages", "");
  for (const m of chat.messages) {
    const label = m.role === "user" ? "You" : "Assistant";
    const body =
      m.role === "assistant"
        ? splitReasoning(m.text, !m.complete && !m.stopped).answer || m.text.trim()
        : m.text.trim();
    if (!body) continue;
    lines.push(`### ${label}`, "", body, "");
  }
  return lines.join("\n").trimEnd() + "\n";
}

import type { Chat } from "../../lib/api";

/** Threads for one model, newest activity first. */
export function threadsForModel(chats: Chat[], modelId: string | null | undefined): Chat[] {
  if (!modelId) return [];
  return chats.filter((c) => c.modelId === modelId).sort((a, b) => (a.updatedAt < b.updatedAt ? 1 : -1));
}

/** Short label for the sidebar: custom title, first user line, or date. */
export function threadTitle(chat: Chat): string {
  const custom = chat.title?.trim();
  if (custom) return custom.length > 48 ? `${custom.slice(0, 47)}…` : custom;
  const user = chat.messages.find((m) => m.role === "user");
  if (user?.text.trim()) {
    const flat = user.text.trim().replace(/\s+/g, " ");
    return flat.length > 48 ? `${flat.slice(0, 47)}…` : flat;
  }
  const d = new Date(chat.createdAt);
  if (!Number.isNaN(d.getTime())) return d.toLocaleDateString();
  return "New chat";
}

/** Case-insensitive filter on title and message text. */
export function filterThreads(threads: Chat[], query: string): Chat[] {
  const q = query.trim().toLowerCase();
  if (!q) return threads;
  return threads.filter((c) => {
    const hay = `${c.title ?? ""}\n${c.messages.map((m) => m.text).join("\n")}`.toLowerCase();
    return hay.includes(q);
  });
}

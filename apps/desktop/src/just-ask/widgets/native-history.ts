import type { WidgetState } from './spec';

// Native model/account chats live in Rust, outside Tug's conversation store.
// This bounded local companion is keyed by their durable chat and message IDs.
const KEY = 'hb:native-chat-widget-progress:v1';
const BUDGET = 500_000;
type Record = { owner: string; key: string; source: string; state: WidgetState };
let deleted: { owner: string; records: Record[] } | null = null;
function read(): Record[] {
  try {
    const raw = localStorage.getItem(KEY);
    if (!raw || raw.length > BUDGET) return [];
    const value: unknown = JSON.parse(raw);
    return Array.isArray(value) ? value.filter(r => r && typeof r.owner === 'string' && typeof r.key === 'string' && typeof r.source === 'string').slice(0, 160) : [];
  } catch { return []; }
}
export function readNativeWidgetState(owner: string, key: string, source: string): unknown {
  return read().find(r => r.owner === owner && r.key === key && r.source === source)?.state;
}
export function saveNativeWidgetState(owner: string, key: string, source: string, state: WidgetState): boolean {
  const records = [{ owner, key, source, state }, ...read().filter(r => r.owner !== owner || r.key !== key)].slice(0, 160);
  while (JSON.stringify(records).length > BUDGET) records.pop();
  try { localStorage.setItem(KEY, JSON.stringify(records)); return true; } catch { return false; }
}
export function deleteNativeWidgetState(chatId: string) {
  const records = read(), owner = `native:${chatId}`;
  deleted = { owner, records: records.filter(r => r.owner === owner) };
  try { localStorage.setItem(KEY, JSON.stringify(records.filter(r => r.owner !== owner))); } catch { /* already local only */ }
}
export function restoreNativeWidgetState(chatId: string) {
  if (deleted?.owner !== `native:${chatId}`) return;
  for (const r of deleted.records) saveNativeWidgetState(r.owner, r.key, r.source, r.state);
  deleted = null;
}

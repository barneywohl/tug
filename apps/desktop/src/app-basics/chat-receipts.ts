import type { AnswerReceipt } from './AnswerFooter';
const KEY = 'hb:answer-receipts:v1';
export function readChatReceipt(id: string): AnswerReceipt | undefined { try { return JSON.parse(localStorage.getItem(KEY) || '{}')[id]; } catch { return undefined; } }
export function saveChatReceipt(id: string, receipt: AnswerReceipt) {
  try { const all = JSON.parse(localStorage.getItem(KEY) || '{}'); delete all[id]; localStorage.setItem(KEY, JSON.stringify(Object.fromEntries([...Object.entries(all), [id, receipt]].slice(-1000)))); } catch { /* Current message still has its receipt. */ }
}

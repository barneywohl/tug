import './basics.css';
export type AnswerReceipt = { who: string; where: 'local' | 'cloud' | 'paired' | 'unknown'; elapsedMs?: number | null; cost?: string | null };
import { uxPolishOn } from '../ux-polish/flag';
import { friendlyModelName } from '../lib/friendly-name';
export function receiptLine(r: AnswerReceipt) {
  const time = r.elapsedMs != null && Number.isFinite(r.elapsedMs) && r.elapsedMs >= 0 ? (r.elapsedMs < 1000 ? "<1 s" : `${Math.round(r.elapsedMs / 1000)} s`) : 'Time not recorded';
  // tug-ux-finetune-op14: a local model reads the same here as in the picker ("Qwen 3 0.6B", not "Qwen3 0.6B").
  const who = uxPolishOn() && r.where === 'local' && r.who ? friendlyModelName(r.who) || r.who : r.who;
  return [who, r.where === 'local' ? 'local' : r.where === 'cloud' ? 'cloud' : r.where === 'paired' ? 'paired computer' : 'Location not recorded', time, r.cost].filter(Boolean).join(' · ');
}
export function AnswerFooter({ receipt }: { receipt: AnswerReceipt }) {
  if (receipt.where === 'local') return <details className="answer-receipt answer-receipt-local">
    <summary>Local run details</summary>
    <p aria-label="Answer details">{receiptLine(receipt)}</p>
  </details>;
  return <p className="answer-receipt" aria-label="Answer details">{receiptLine(receipt)}</p>;
}

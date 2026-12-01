import { machinePicks, type ModelPick } from './model-picks';
import { QWEN3_1_7B } from '../home/bundled-models';
import { fmtGb } from '../lib/format';
import { memoryFit } from '../lib/model-access';
import type { Fit } from '../lib/fit';

export function ModelPicks({ memoryBytes, onChoose, disabled = false, excludeStarter = false, starterFit, machine = "computer" }: {
  memoryBytes: number; starterFit?: Fit; machine?: string; onChoose: (pick: ModelPick) => void; disabled?: boolean; excludeStarter?: boolean;
}) {
  const fit = memoryFit({fit: starterFit}, machine);
  return <>{machinePicks(memoryBytes, { ...QWEN3_1_7B, size: fmtGb(QWEN3_1_7B.sizeBytes), minMemoryGb: 8 }).filter(p => !excludeStarter || p.id !== QWEN3_1_7B.id).map(p =>
    <article className={`model-pick${p.id === QWEN3_1_7B.id ? ' model-pick-default' : ''}`} key={p.id}>
      <p className="pick-label">{p.id === QWEN3_1_7B.id ? 'Suggested first download' : 'Another option'}</p>
      <h2>{p.label}</h2><p>{p.note}</p>
      <p className="quiet">{p.size}{p.id === QWEN3_1_7B.id ? "" : " · file size estimate"}</p>
      <p className="quiet">{p.id === QWEN3_1_7B.id && fit.tone !== "unknown" ? fit.line : "Fit unknown"}</p>
      <button className={p.id === QWEN3_1_7B.id ? 'btn sm' : 'btn-quiet'} disabled={disabled} onClick={() => onChoose(p)}>
        {p.id === QWEN3_1_7B.id ? 'Open recommended starter' : `Choose ${p.label}`}
      </button>
    </article>)}</>;
}

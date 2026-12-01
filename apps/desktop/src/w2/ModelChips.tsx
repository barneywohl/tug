import { readinessOf, type Program } from "../lib/bridge";
import { fitOf } from "../lib/fit";
import { fmtGb } from "../lib/format";
import { W2 } from "../lib/locks-w2w5";

export function ModelChips({ program, checking = false }: { program: Program; checking?: boolean }) {
  const readiness = readinessOf(program);
  return <div className="model-chips">
    <span className={`model-chip ${readiness}`} data-testid="model-readiness" data-readiness={readiness}>
      {checking ? W2.CHECKING_CHIP : readiness === "ready" ? W2.READY_CHIP(program.fileSizeBytes ? fmtGb(program.fileSizeBytes) : null) : readiness === "unknown" ? "Not confirmed" : W2.UNAVAILABLE_CHIP}
    </span>
    {fitOf(program).class === "tooBig" ? <span className="model-chip too-big" data-testid="model-too-big">{W2.TOO_BIG_CHIP}</span> : null}
  </div>;
}

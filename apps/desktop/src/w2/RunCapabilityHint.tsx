import { RUN_ANYTHING_CAPABILITY } from "../lib/convergence";
import { desktopRunConfirmationLine, type DesktopRunPlanResult } from "../lib/desktop-run-capability";

/** Flagged confirmation/refusal line from the native-backed desktop run planner. */
export function RunCapabilityHint({ plan }: { plan: DesktopRunPlanResult | null }) {
  if (!RUN_ANYTHING_CAPABILITY || !plan) return null;
  return <p className="subtle-note" data-run-capability={plan.status}>{desktopRunConfirmationLine(plan)}</p>;
}

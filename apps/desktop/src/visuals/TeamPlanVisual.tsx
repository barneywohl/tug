type PlanStep = {
  id: string;
  title: string;
  model?: string | null;
  effort?: string | null;
  status: "pending" | "working" | "waiting" | "done" | "blocked";
};

export function TeamPlanVisual({ steps, title = "Team plan" }: { steps: PlanStep[]; title?: string }) {
  return (
    <section className="hb-visual hb-team-plan" aria-labelledby="hb-plan-title">
      <header className="hb-visual-header">
        <h3 id="hb-plan-title">{title}</h3>
      </header>
      <ol className="hb-plan-steps">
        {steps.map((step, index) => (
          <li key={step.id} className={`hb-plan-step is-${step.status}`}>
            <span className="hb-plan-index" aria-hidden="true">{index + 1}</span>
            <div>
              <strong>{step.title}</strong>
              <p className="hb-visual-sub">
                {[step.model, step.effort].filter(Boolean).join(" · ") || "Route not reported"}
              </p>
              <span className="hb-plan-status">{statusLabel(step.status)}</span>
            </div>
          </li>
        ))}
      </ol>
    </section>
  );
}

function statusLabel(status: PlanStep["status"]) {
  return ({ pending: "Pending", working: "Working", waiting: "Waiting", done: "Done", blocked: "Blocked" })[status];
}

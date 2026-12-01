/**
 * DA-1…DA-4 — the 3-question estimate. Renders on the probe-fail path (W2A-3)
 * and the F2-S7 machine-unknown path, one question per screen (frames
 * experience-agents desktop-da1_q1/q2/q3/qresult).
 *
 * The estimate is ONLY ever a guess: "Not sure" pushes it conservative (weak),
 * the hedge line always renders with it, and nothing downstream treats it as a
 * measurement — Discover only orders smaller programs first on a weak guess
 * while no real machine measurement exists. Answers stay on this Mac
 * (localStorage in the app's own webview; nothing is sent).
 *
 * Q3 reuses the one-question cards (DA-3). Its quiet line is WQ-5b — the
 * convergence supersession of the WQ-5 wording DA-3 cites — because a tap on
 * a withheld program only gets it ready once its files are checked.
 */
import { useEffect, useState } from "react";
import { catalogStore, useCatalogStore } from "../lib/catalog-store";
import { modelIdentity, type Program } from "../lib/bridge";
import { ModelChips } from "../w2/ModelChips";
import { fitOf } from "../lib/fit";
import { fitRow } from "../w2/Discover";
import { ModelChoiceLabel } from "./screens";
import { Frame } from "./Frame";
import { W1, applyMachineSlot } from "../lib/strings";
import { pickCandidate, type PrepChoice } from "./prep";
import { firstRunFits } from "./first-run-fit";

export type Estimate = "strong" | "weak";
const ESTIMATE_KEY = "hb.estimate.v1";

export function readEstimate(): Estimate | null {
  try {
    const v = window.localStorage.getItem(ESTIMATE_KEY);
    return v === "strong" || v === "weak" ? v : null;
  } catch {
    return null;
  }
}

function writeEstimate(e: Estimate) {
  try {
    window.localStorage.setItem(ESTIMATE_KEY, e);
  } catch {
    /* not remembered; the result screen still shows it */
  }
}

type Age = "new" | "mid" | "old" | "unsure";
type Load = "quick" | "slows" | "struggles" | "unsure";

/** Strong only on two confident good answers; any "Not sure" pushes it weak. */
export function estimateFrom(age: Age, load: Load): Estimate {
  return (age === "new" || age === "mid") && load === "quick" ? "strong" : "weak";
}

export function recommendFromAnswers(programs: Program[], choice: PrepChoice, estimate: Estimate, physicalMemoryBytes: number): Program | null {
  const eligible = programs.filter((p) => firstRunFits(p, physicalMemoryBytes));
  return (estimate === "strong" ? pickCandidate(eligible, choice, "largest-ready") : null)
    ?? pickCandidate(eligible, choice);
}

export function Questionnaire({
  os,
  onDone,
  onClose,
  physicalMemoryBytes,
  fixtureStep,
  fixtureEstimate,
}: {
  os: string;
  /** `See programs that fit` → Discover. */
  onDone: (modelId?: string) => void;
  onClose: () => void;
  physicalMemoryBytes?: number;
  /** Review only. */
  fixtureStep?: 1 | 2 | 3 | 4;
  fixtureEstimate?: Estimate;
}) {
  const [step, setStep] = useState<1 | 2 | 3 | 4>(fixtureStep ?? 1);
  const [choice, setChoice] = useState<PrepChoice>("chat");
  const catalog = useCatalogStore();
  useEffect(() => { if (step === 4) void catalogStore.ensureLoaded(); }, [step]);
  useEffect(() => {
    const closeOnEscape = (event: KeyboardEvent) => {
      if (event.key === "Escape") { event.preventDefault(); onClose(); }
    };
    window.addEventListener("keydown", closeOnEscape);
    return () => window.removeEventListener("keydown", closeOnEscape);
  }, [onClose]);
  const [age, setAge] = useState<Age>("unsure");
  const [estimate, setEstimate] = useState<Estimate>(fixtureEstimate ?? "weak");
  const machineBytes = physicalMemoryBytes || catalog.machine?.bytes || 0;
  const recommended = recommendFromAnswers(catalog.view?.catalog?.programs ?? [], choice, estimate, machineBytes);
  const slot = (t: string) => applyMachineSlot(t, os);

  const answerAge = (a: Age) => {
    setAge(a);
    setStep(2);
  };
  const answerLoad = (l: Load) => {
    const e = estimateFrom(age, l);
    setEstimate(e);
    writeEstimate(e);
    setStep(3);
  };
  const pick = (choice: PrepChoice | null) => {
    setChoice(choice ?? "chat");
    setStep(4);
  };

  const navigation = <nav aria-label="Quiz navigation">
    <button className="btn-quiet" onClick={() => step === 1 ? onClose() : setStep((step - 1) as 1 | 2 | 3)}>Back</button>
    <button className="btn-quiet" onClick={onClose}>Close</button>
  </nav>;

  const cards = (items: { t: string; d?: string; on: () => void }[]) => (
    <div className="cards">
      {items.map((c) => (
        <button key={c.t} className="card" onClick={c.on}>
          <div className="t">{c.t}</div>
          {c.d ? <div className="d">{c.d}</div> : null}
        </button>
      ))}
    </div>
  );

  if (step === 1) {
    return (
      <Frame tag="DA-1 · QUESTION 1">
        {navigation}
        <div className="eyebrow">{W1.DA_Q(1)}</div>
        <h1>{W1.DA1_H}</h1>
        {cards([
          { t: W1.DA1_A, on: () => answerAge("new") },
          { t: W1.DA1_B, on: () => answerAge("mid") },
          { t: W1.DA1_C, on: () => answerAge("old") },
        ])}
        <button className="btn-quiet" onClick={() => answerAge("unsure")}>
          {W1.DA_NOTSURE}
        </button>
        <p className="quiet">{slot(W1.DA1_PRIVACY)}</p>
      </Frame>
    );
  }
  if (step === 2) {
    return (
      <Frame tag="DA-2 · QUESTION 2">
        {navigation}
        <div className="eyebrow">{W1.DA_Q(2)}</div>
        <h1>{W1.DA2_H}</h1>
        {cards([
          { t: W1.DA2_A, on: () => answerLoad("quick") },
          { t: W1.DA2_B, on: () => answerLoad("slows") },
          { t: W1.DA2_C, on: () => answerLoad("struggles") },
        ])}
        <button className="btn-quiet" onClick={() => answerLoad("unsure")}>
          {W1.DA_NOTSURE}
        </button>
      </Frame>
    );
  }
  if (step === 3) {
    return (
      <Frame tag="DA-3 · QUESTION 3">
        {navigation}
        <div className="eyebrow">{W1.DA_Q(3)}</div>
        <h1>{W1.WQ_1}</h1>
        {cards([
          { t: W1.WQ_2_T, d: W1.WQ_2_D, on: () => pick("chat") },
          { t: W1.WQ_3_T, d: W1.WQ_3_D, on: () => pick("writing") },
          { t: W1.WQ_4_T, d: W1.WQ_4_D, on: () => pick(null) },
        ])}
        <p className="quiet">{W1.DA3_NOTE}</p>
      </Frame>
    );
  }
  return (
    <Frame tag="DA-4 · RESULT">
      {navigation}
      <h1>{W1.DA4_H}</h1>
      {recommended ? <>
        <h2>{modelIdentity(recommended).split("/").pop()}</h2>
        <ModelChoiceLabel program={recommended} />
        <ModelChips program={recommended} />
        {fitRow(fitOf(recommended, machineBytes), os)}
      </> : <p role="status">{catalog.loading ? "Getting the model list…" : !machineBytes ? "Memory couldn’t be checked. Check this computer before choosing a model." : catalog.view?.error ? "The catalog couldn’t be reached. Try again from Discover." : "No model found for this choice."}</p>}
      {/* The hedge is never omitted — the estimate never renders without it. */}
      <p className="quiet hedge">{W1.DA4_HEDGE}</p>
      <div>
        <button className="btn" disabled={!recommended} onClick={() => onDone(recommended?.id)}>
          View model
        </button>
      </div>
      {!recommended && !catalog.loading ? <button className="btn-quiet" onClick={() => onDone()}>Browse all models</button> : null}
      <div>
        <button className="btn-quiet" onClick={() => setStep(1)}>
          {W1.DA4_OVER}
        </button>
      </div>
    </Frame>
  );
}

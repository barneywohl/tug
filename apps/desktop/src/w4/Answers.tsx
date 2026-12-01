/**
 * W4 Answers section — four symptom-first cards (frames/answers_final).
 * Static content; cards 1 and 4 deep-link into Discover. A link renders only
 * when its target exists (S6 spec: a link that goes nowhere is worse than none).
 * No byline, no qualifiers, never more than four cards.
 */
import { W4 } from "../lib/locks-w3w4";
import { SIMPLE_COPY } from "../lib/simple-app";

export function Answers({ onDiscover, onQuestions, reviewTag, embedded = false }: { onDiscover?: () => void; onQuestions?: () => void; reviewTag?: string; embedded?: boolean }) {
  const card = (q: string, a: string, link?: { label: string; go?: () => void }) => (
    <div className="row-card" key={q}>
      <p className="t">{q}</p>
      <p className="b">{a}</p>
      {link && link.go ? (
        <button className="link strong" onClick={link.go}>
          {link.label}
        </button>
      ) : null}
    </div>
  );
  const cards = (
    <>
      {card(W4.ANS_1_Q, W4.ANS_1_A, { label: W4.ANS_1_LINK, go: onQuestions })}
      {card(W4.ANS_2_Q, W4.ANS_2_A)}
      {card(W4.ANS_3_Q, W4.ANS_3_A)}
      {card(W4.ANS_4_Q, W4.ANS_4_A, { label: W4.ANS_4_LINK, go: onDiscover })}
    </>
  );
  // HB_SIMPLE_APP: the same four cards, folded into Home as "Questions people ask".
  if (embedded) {
    return (
      <section className="simple-section" aria-labelledby="home-qa-h">
        <h2 id="home-qa-h">{SIMPLE_COPY.HOME_QA_H}</h2>
        {cards}
      </section>
    );
  }
  return (
    <div className="page">
      {reviewTag ? <div className="dev-tag">{reviewTag}</div> : null}
      <h1>{W4.ANS_H}</h1>
      <p className="lede">{W4.ANS_LEDE}</p>
      <p className="quiet">{W4.ANS_QUIET}</p>
      {cards}
    </div>
  );
}

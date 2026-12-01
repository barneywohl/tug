import { Fragment } from "react";
import { FormattedReply } from "../visuals/FormattedReply";
import type { Citation } from "./api";
export function CitedText({ text, citations, onOpen }: { text: string; citations: Citation[]; onOpen: (c: Citation) => void }) {
  const coverage = citations.find(source => source.totalSections !== undefined && source.usedSections !== undefined);
  return <><FormattedReply text={text} renderText={text => <>{text.split(/(\[\d{1,4}\])/g).map((part, i) => {
    const match = /^\[(\d+)\]$/.exec(part);
    if (!match) return <Fragment key={i}>{part}</Fragment>;
    const citation = citations.find(c => c.number === Number(match[1]));
    return citation ? <button key={i} className="citation-link" aria-label={`Source ${citation.number}: ${citation.name}, ${citation.location}`} onClick={() => onOpen(citation)}>{part}</button> : <span key={i} className="citation-missing" title="The model did not supply a valid source for this number.">{part} (source unavailable)</span>;
  })}</>} />{coverage ? <p className="quiet" role="status">This used {coverage.usedSections} of {coverage.totalSections} sections of the file.</p> : null}</>;
}

//! Context-sized retrieval with no network, index service or model download.
use super::*;

/// A conservative byte-based estimate, not the selected model's tokenizer.
/// UTF-8 bytes avoid understating CJK and emoji the way chars / 4 would.
pub fn estimate_tokens(text: &str) -> usize {
    (text.len() + 2) / 3
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContextBudget {
    pub capacity: usize,
    pub reserved: usize,
    pub draft_tokens: usize,
    pub history_tokens: usize,
    pub attachment_tokens: usize,
    pub available_tokens: usize,
    pub strategy: String,
}

pub fn budget(index: &Index, draft: &str, history: &str, capacity: usize) -> ContextBudget {
    let capacity = capacity.clamp(256, 131_072);
    let draft_tokens = estimate_tokens(draft);
    let history_tokens = estimate_tokens(history);
    let selected = mentioned_documents(index, draft);
    let docs: Vec<_> = index
        .documents
        .iter()
        .filter(|d| selected.is_empty() || selected.contains(&d.id))
        .collect();
    // Keep the source instructions and output format inside the prompt budget.
    let wrapper_tokens = if docs.iter().any(|d| d.image_base64.is_none()) {
        estimate_tokens(&prompt("", &[]))
    } else {
        0
    };
    let reserved = (RESERVED_TOKENS + wrapper_tokens).min(capacity);
    let attachment_tokens = docs.iter().map(|d| document_tokens(d)).sum();
    let image_tokens: usize = docs
        .iter()
        .filter(|d| d.image_base64.is_some())
        .map(|d| document_tokens(d))
        .sum();
    let available_tokens =
        capacity.saturating_sub(reserved + draft_tokens + history_tokens + image_tokens);
    let text_tokens: usize = docs
        .iter()
        .filter(|d| d.image_base64.is_none())
        .map(|d| document_tokens(d) + d.pages.len() * 32)
        .sum();
    ContextBudget {
        capacity,
        reserved,
        draft_tokens,
        history_tokens,
        attachment_tokens,
        available_tokens,
        strategy: if text_tokens > available_tokens {
            "retrieval"
        } else {
            "full"
        }
        .into(),
    }
}

pub(crate) fn mentioned_documents(index: &Index, query: &str) -> HashSet<String> {
    index
        .documents
        .iter()
        .filter(|d| {
            let quoted = format!("@\"{}\"", d.name);
            if query.contains(&quoted) {
                return true;
            }
            let mention = format!("@{}", d.name);
            query.match_indices(&mention).any(|(start, _)| {
                let after = &query[start + mention.len()..];
                let boundary = |c: char| {
                    c.is_whitespace() || matches!(c, ',' | ':' | ';' | '?' | '!' | ')')
                };
                after.is_empty()
                    || after.starts_with(boundary)
                    // A sentence-ending dot is punctuation; .backup is part of a name.
                    || after.strip_prefix('.').is_some_and(|rest| {
                        rest.is_empty() || rest.starts_with(boundary)
                    })
            })
        })
        .map(|d| d.id.clone())
        .collect()
}

fn is_cjk(c: char) -> bool {
    matches!(c as u32, 0x1100..=0x11ff | 0x3040..=0x30ff | 0x3130..=0x318f | 0x31f0..=0x31ff | 0x3400..=0x9fff
        | 0xac00..=0xd7af | 0xf900..=0xfaff | 0xff66..=0xff9f | 0x20000..=0x3134f)
}

fn terms(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric() && c != '_')
        .map(str::to_lowercase)
        .flat_map(|word| {
            // CJK has no spaces: split each word into script runs. A Latin or digit run stays
            // one term ("iphone的价格" still matches "iphone"); a CJK run gives its characters
            // and their bigrams, so one-character questions match too.
            let mut out = Vec::new();
            let chars: Vec<_> = word.chars().collect();
            for run in chars.chunk_by(|a, b| is_cjk(*a) == is_cjk(*b)) {
                if !is_cjk(run[0]) { out.push(run.iter().collect::<String>()); continue; }
                out.extend(run.iter().map(char::to_string));
                out.extend(run.windows(2).map(|pair| pair.iter().collect::<String>()));
            }
            out
        })
        .filter(|s| {
            !s.is_empty()
                && !matches!(
                    s.as_str(),
                    "a" | "an"
                        | "the"
                        | "is"
                        | "are"
                        | "was"
                        | "were"
                        | "be"
                        | "to"
                        | "of"
                        | "in"
                        | "and"
                        | "or"
                        | "for"
                        | "with"
                        | "this"
                        | "that"
                        | "it"
                        | "what"
                        | "which"
                        | "how"
                        | "when"
                        | "does"
                        | "do"
                        | "can"
                        | "please"
                        | "tell"
                        | "me"
                        | "about"
                        | "file"
                )
        })
        .collect()
}

fn citation(doc: &Document, page: &Page, start: usize, end: usize) -> Citation {
    Citation {
        number: 0,
        document_id: doc.id.clone(),
        name: doc.name.clone(),
        location: format!(
            "{} {}",
            if doc.kind == "pdf" { "Page" } else { "Section" },
            page.number
        ),
        page: page.number,
        start,
        end,
        quote: page.text[start..end].into(),
        source_sha: doc.sha256.clone(),
        used_sections: None, total_sections: None,
    }
}
fn cost(c: &Citation) -> usize {
    estimate_tokens(&c.quote) + estimate_tokens(&c.name) + 24
}

pub fn retrieve_with_budget(
    data: &Path,
    chat: &str,
    query: &str,
    max_tokens: usize,
    cancel: &AtomicBool,
) -> Result<Vec<Citation>, String> {
    check_cancel(cancel)?;
    let index = read(data, chat)?;
    let mentions = mentioned_documents(&index, query);
    let docs: Vec<_> = index
        .documents
        .iter()
        .filter(|d| d.image_base64.is_none() && (mentions.is_empty() || mentions.contains(&d.id)))
        .collect();
    if docs.is_empty() {
        return Ok(vec![]);
    }
    if max_tokens < 64 {
        return Err("This conversation has no room for file context. Start a new chat or shorten your message.".into());
    }
    let query_terms: HashSet<_> = terms(query).into_iter().collect();
    let passages: Vec<_> = docs
        .iter()
        .flat_map(|doc| doc.pages.iter().map(move |page| (*doc, page)))
        .collect();
    let passage_terms: Vec<HashSet<String>> = passages
        .iter()
        .map(|(_, p)| terms(&p.text).into_iter().collect())
        .collect();
    let weights: HashMap<&String, f32> = query_terms
        .iter()
        .map(|q| {
            let containing = passage_terms
                .iter()
                .filter(|terms| terms.contains(q))
                .count();
            (
                q,
                (1.0 + (passages.len() as f32 + 1.0) / (containing as f32 + 1.0)).ln(),
            )
        })
        .collect();
    let score = |name: &str, text: &str| -> f32 {
        let mut counts = HashMap::<String, usize>::new();
        for word in terms(text) {
            *counts.entry(word).or_default() += 1;
        }
        let names = terms(name);
        weights
            .iter()
            .map(|(q, idf)| {
                let frequency = counts.get(*q).copied().unwrap_or(0) as f32;
                idf * (frequency / (frequency + 1.2)) + if names.contains(q) { 2.0 } else { 0.0 }
            })
            .sum::<f32>()
    };
    let mut complete: Vec<_> = passages
        .iter()
        .map(|(d, p)| (score(&d.name, &p.text), citation(d, p, 0, p.text.len())))
        .collect();
    complete.sort_by(|a, b| b.0.total_cmp(&a.0));
    let complete_cost: usize = complete.iter().map(|(_, c)| cost(c)).sum();
    let mut selected = if complete_cost <= max_tokens {
        complete.into_iter().map(|(_, c)| c).collect::<Vec<_>>()
    } else {
        let mut scored: Vec<_> = index
            .chunks
            .iter()
            .filter_map(|chunk| {
                let doc = docs.iter().find(|d| d.id == chunk.document_id)?;
                let page = doc.pages.iter().find(|p| p.number == chunk.page)?;
                if page.text.get(chunk.start..chunk.end) != Some(chunk.text.as_str()) {
                    return None;
                }
                Some((
                    score(&doc.name, &chunk.text),
                    citation(doc, page, chunk.start, chunk.end),
                ))
            })
            .collect();
        scored.sort_by(|a, b| b.0.total_cmp(&a.0));
        if scored.iter().all(|(score, _)| *score == 0.0) && !scored.is_empty() {
            let average = scored.iter().map(|(_, source)| cost(source)).sum::<usize>() / scored.len();
            let take = (max_tokens / average.max(1)).clamp(1, 24).min(scored.len());
            let mut sampled = Vec::new();
            let mut positions = HashSet::new();
            for i in 0..take {
                let position = if take == 1 { scored.len() / 2 } else { i * (scored.len() - 1) / (take - 1) };
                positions.insert(position);
                sampled.push(scored[position].clone());
            }
            sampled.extend(scored.into_iter().enumerate().filter_map(|(i, candidate)| (!positions.contains(&i)).then_some(candidate)));
            scored = sampled;
        }
        let mut selected: Vec<Citation> = Vec::new();
        let mut remaining = max_tokens;
        for (_, candidate) in scored {
            check_cancel(cancel)?;
            let overlapping: Vec<usize> = selected
                .iter()
                .enumerate()
                .filter_map(|(i, source)| {
                    (source.document_id == candidate.document_id
                        && source.page == candidate.page
                        && source.start < candidate.end
                        && candidate.start < source.end)
                        .then_some(i)
                })
                .collect();
            if !overlapping.is_empty() {
                // A matching identifier can end one chunk while its value begins
                // the next. Preserve the complete overlapping span instead of
                // dropping the later chunk (which loses that value).
                let start = overlapping
                    .iter()
                    .fold(candidate.start, |start, i| start.min(selected[*i].start));
                let end = overlapping
                    .iter()
                    .fold(candidate.end, |end, i| end.max(selected[*i].end));
                let previous_cost: usize = overlapping.iter().map(|i| cost(&selected[*i])).sum();
                let Some(page) = docs
                    .iter()
                    .find(|d| d.id == candidate.document_id)
                    .and_then(|d| d.pages.iter().find(|p| p.number == candidate.page))
                else {
                    continue;
                };
                let Some(quote) = page.text.get(start..end) else {
                    continue;
                };
                let mut merged = candidate;
                merged.start = start;
                merged.end = end;
                merged.quote = quote.into();
                let merged_cost = cost(&merged);
                if merged_cost <= remaining + previous_cost {
                    remaining = remaining + previous_cost - merged_cost;
                    let position = overlapping[0];
                    for i in overlapping.iter().rev() {
                        selected.remove(*i);
                    }
                    selected.insert(position, merged);
                }
                continue;
            }
            let needed = cost(&candidate);
            if needed > remaining || selected.len() >= 24 {
                continue;
            }
            selected.push(candidate);
            remaining -= needed;
            // Even a few remaining tokens may complete an overlapping source.
            // Keep checking later chunks for affordable merges before finishing.
        }
        selected
    };
    if complete_cost > max_tokens {
        let chunks: Vec<_> = index.chunks.iter().filter(|chunk| docs.iter().any(|doc| doc.id == chunk.document_id)).collect();
        let used = chunks.iter().filter(|chunk| selected.iter().any(|source| source.document_id == chunk.document_id && source.page == chunk.page && source.start <= chunk.start && source.end >= chunk.end)).count();
        if used < chunks.len() {
            if let Some(first) = selected.first_mut() { first.used_sections = Some(used); first.total_sections = Some(chunks.len()); }
        }
    }
    for (i, citation) in selected.iter_mut().enumerate() {
        citation.number = i + 1;
    }
    if selected.is_empty() {
        return Err("There is too little room for a source passage. Start a new chat or shorten your message.".into());
    }
    Ok(selected)
}

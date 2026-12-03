//! 0.2.116 A-file-chat: small models echoed the reply format ("Answer: [1] Sources: [1]") and the app
//! showed that shell as the answer. These replies were captured from Qwen3 0.6B (Q4_K_M, llama.cpp,
//! temp 0.7, top_k 40, top_p 0.9) given the 0.2.115 prompt() over ~20 retrieved passages.
use super::*;
use crate::engine::{GenMessage, GenerateRequest};

fn refs() -> Vec<Citation> {
    let text = ["The Riverside garden grew from 42 to 67 households in 2025.", "Dev Patel takes over as treasurer in January."];
    text.iter().enumerate().map(|(i, t)| Citation {
        number: i + 1, document_id: "doc".into(), name: "report.pdf".into(), location: format!("Page {}", i + 1),
        page: i + 1, start: 0, end: t.len(), quote: (*t).into(), source_sha: "a".repeat(64),
        used_sections: None, total_sections: None,
    }).collect()
}
fn request(question: &str) -> GenerateRequest {
    GenerateRequest {
        images: vec![], local_only: true, chat_id: "chat".into(), message_id: "reply".into(), max_tokens: 4096, deterministic: false,
        messages: vec![
            GenMessage { role: "system".into(), content: "You are Tug.\n/no_think".into() },
            GenMessage { role: "user".into(), content: prompt(question, &refs()) },
        ],
    }
}
const SUMMARY: &str = "Summarize this file";
/// Exact small-model outputs that carry no answer.
const SHELLS: [&str; 9] = [
    "Answer: [1] Sources: [1]",
    "Answer: [1]\nSources: [1]",
    "Sources: none.",
    "Citation: [1]",
    "**Citations:** [1, 2] report.pdf (Page 1)",
    "Answer: [1] report.pdf (Page 1). Sources: [1].",
    "Answer: your answer to the question.\nSources: the supporting passage numbers in square brackets, for example [1].",
    "<think>\nThe person wants a summary of the file.\n</think>\n\n",
    "",
];

#[test]
fn a_file_chat_template_echo_is_detected_as_no_answer() {
    for shell in SHELLS {
        assert!(reply_is_empty(shell, SUMMARY, &refs()), "shell shown as an answer: {shell:?}");
    }
}

#[test]
fn a_file_chat_template_echo_is_retried_once_in_a_plainer_format() {
    for shell in SHELLS {
        let asked = retry_request(shell, &refs(), &request(SUMMARY)).map(|r| r.messages.last().unwrap().content.clone());
        let out = final_reply(shell, &refs(), &request(SUMMARY), Some("The garden grew to 67 households [1]. Dev Patel is the new treasurer [2]."));
        assert_eq!(out.as_deref(), Some("The garden grew to 67 households [1]. Dev Patel is the new treasurer [2]."), "{shell:?}");
        let asked = asked.expect("a shell reply is retried once");
        assert!(asked.contains("Dev Patel takes over as treasurer"), "the retry keeps the passages");
        assert!(asked.contains(SUMMARY), "the retry keeps the request");
        assert!(!asked.contains("Answer:") && !asked.contains("Sources:"), "the retry has no fill-in labels: {asked}");
    }
}

#[test]
fn a_file_chat_second_empty_reply_shows_an_honest_message() {
    let out = final_reply("Sources: none.", &refs(), &request(SUMMARY), Some("Answer: [1] Sources: [1]"));
    assert_eq!(out.as_deref(), Some(NO_ANSWER));
    let out = final_reply("Answer: [1]", &refs(), &request(SUMMARY), None);
    assert_eq!(out.as_deref(), Some(NO_ANSWER));
    assert!(!NO_ANSWER.contains('\u{2014}') && !NO_ANSWER.contains('\u{2013}'));
}

#[test]
fn a_file_chat_real_answers_are_kept_and_never_retried() {
    for (reply, question) in [
        ("Answer: The garden grew to 67 households. Sources: [1].", SUMMARY),
        ("Dev Patel [2].", "Who is the new treasurer?"),
        ("Yes [1].", "Did the garden grow?"),
        ("09:15 [1]", "When does the ferry leave?"),
        ("The citation gives 09:15 as the departure time [1].", SUMMARY),
        // An honest no to a question is an answer.
        ("The files do not contain the answer. Sources: none.", "Who is the mayor?"),
    ] {
        assert!(!reply_is_empty(reply, question, &refs()), "{reply:?}");
        assert!(retry_request(reply, &refs(), &request(question)).is_none(), "retried a real answer: {reply:?}");
        let out = final_reply(reply, &refs(), &request(question), None);
        assert_eq!(out, crate::store::with_source_footer(reply, &refs()));
    }
    // An uncited real answer keeps the labelled source footer.
    let out = final_reply("The garden grew to 67 households.", &refs(), &request(SUMMARY), None).unwrap();
    assert!(out.contains("did not cite its answer"));
}

#[test]
fn a_file_chat_prompt_has_no_fill_in_reply_template() {
    for question in [SUMMARY, "Who is the new treasurer?"] {
        let p = prompt(question, &refs());
        assert!(p.contains("[1] report.pdf (Page 1)") && p.contains("[2] report.pdf (Page 2)"));
        assert!(p.contains(question));
        for echo in ["Answer:", "Sources:", "Reply format", "your answer to the question"] {
            assert!(!p.contains(echo), "{echo:?} invites a small model to copy the template: {p}");
        }
    }
    // A summary always has an answer when passages exist; do not offer the "not in the files" exit.
    let summary = prompt(SUMMARY, &refs());
    assert!(!summary.contains("say so") && !summary.contains("do not have") && !summary.contains("do not answer"), "{summary}");
    assert!(prompt("Who is the new treasurer?", &refs()).contains("say so"));
}

#[test]
fn a_file_chat_non_file_replies_are_untouched() {
    assert!(retry_request("Sources: none.", &[], &request(SUMMARY)).is_none());
    assert_eq!(final_reply("Sources: none.", &[], &request(SUMMARY), None), None);
}

// ---- review r1 (A2-file-chat) ----

#[test]
fn a2_short_answers_that_reuse_question_words_are_answers() {
    for (reply, question) in [
        ("Plan B [2]", "Which plan is cheaper, plan A or plan B?"),
        ("Plan B [2].", "Which plan is cheaper, plan A or plan B?"),
        ("Dev Patel [2].", "Who is treasurer, Dev Patel or Ana Ruiz?"),
        ("Yes [1]", "Does it say the garden grew?"),
        ("June 30 [3]", "When does the lease end?"),
        ("The lease does not contain a due date [1].", "Does it say when rent is due?"),
        ("The report does not answer this. It covers 2025 only [1].", SUMMARY),
    ] {
        assert!(!reply_is_empty(reply, question, &refs()), "{reply:?} to {question:?} is an answer");
        assert_eq!(final_reply(reply, &refs(), &request(question), None), crate::store::with_source_footer(reply, &refs()));
    }
}

#[test]
fn a2_only_explicit_summary_requests_get_the_summary_prompt() {
    for q in ["Does it say when rent is due?", "What is in this lease about pets?", "Is this about the 2025 season?", "What does it say about pets?"] {
        assert!(prompt(q, &refs()).contains("Answer the question from the passages"), "{q}");
    }
    for q in ["Summarize this file", "Give me a summary", "summarise the PDF", "An overview please"] {
        assert!(prompt(q, &refs()).contains("Summarize what the passages say"), "{q}");
    }
}

#[test]
fn a2_page_label_removal_respects_word_boundaries() {
    // "Page 1" is citation 1's location; "Page 12" is part of a real answer.
    assert!(!reply_is_empty("Page 12 [1]", "Which page lists the fees?", &refs()));
    assert!(reply_is_empty("report.pdf (Page 1) [1]", "Which page lists the fees?", &refs()));
}

#[test]
fn a2_retry_request_is_capped_and_only_for_empty_replies() {
    let retry = retry_request("Sources: none.", &refs(), &request(SUMMARY)).expect("an empty reply is retried");
    assert!(retry.max_tokens <= RETRY_TOKENS && RETRY_TOKENS <= 512);
    assert_eq!(retry.message_id, "reply");
    assert!(retry.messages.last().unwrap().content.contains("Dev Patel takes over as treasurer"));
    assert!(retry_request("Plan B [2]", &refs(), &request("Which plan is cheaper, plan A or plan B?")).is_none());
    assert!(retry_request("Sources: none.", &[], &request(SUMMARY)).is_none());
}

/// The engine-thread wiring: the quiet retry runs inside the same busy flag, and Stop during it is a
/// normal stopped reply that keeps the first text, never the no-answer line.
#[test]
fn a2_stop_during_the_quiet_retry_is_a_stopped_reply() {
    use crate::engine::runtime::EngineRuntime;
    use crate::engine::*;
    use crate::store::{new_id, now_iso, Chat, ChatMessage, Store};
    use std::sync::atomic::AtomicU32;
    struct Probe { calls: Arc<AtomicU32>, retry_max: Arc<AtomicU32>, loaded: bool }
    impl Engine for Probe {
        fn name(&self) -> &'static str { "probe" }
        fn load(&mut self, _: &LoadRequest, _: Arc<dyn EngineSink>, _: &AtomicBool) -> Result<Loaded, EngineError> {
            self.loaded = true;
            Ok(Loaded { device: Device::Cpu, gpu_layers: 0, gpu_expected: false, load_ms: 1 })
        }
        fn generate(&mut self, req: &GenerateRequest, sink: Arc<dyn EngineSink>, stop: &AtomicBool) -> Result<GenerateOutcome, EngineError> {
            if self.calls.fetch_add(1, Ordering::SeqCst) == 0 {
                sink.emit(EngineEvent::Token { chat_id: req.chat_id.clone(), message_id: req.message_id.clone(), text: "Sources: none.".into() });
                return Ok(GenerateOutcome::Complete { tokens: 3, first_token_ms: Some(1), history_complete: true, context_fill_pct: None });
            }
            self.retry_max.store(req.max_tokens, Ordering::SeqCst);
            while !stop.load(Ordering::SeqCst) { std::thread::sleep(std::time::Duration::from_millis(1)); }
            Ok(GenerateOutcome::Stopped { tokens: 0 })
        }
        fn unload(&mut self) { self.loaded = false; }
        fn status(&self) -> EngineStatus {
            let mut s = EngineStatus::idle("probe");
            if self.loaded { s.state = EngineStateKind::Ready; }
            s
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let store = Store::new(dir.path());
    let (chat_id, msg_id) = (new_id(), new_id());
    let msg = |id: String, role: &str, text: &str, citations: Vec<Citation>, complete: bool| ChatMessage {
        model_id: None, model_name: None, citations, id, role: role.into(), text: text.into(), complete, length_limited: false, stopped: false,
    };
    store.flush_chat(&Chat {
        tug: false, local_only: true, id: chat_id.clone(), model_id: "m".into(), model_name: "M".into(),
        messages: vec![msg(new_id(), "user", SUMMARY, vec![], true), msg(msg_id.clone(), "assistant", "", refs(), false)],
        created_at: now_iso(), updated_at: now_iso(), generating: true, system_prompt: None, title: None,
    }).unwrap();
    let sink = Arc::new(RecordingSink::default());
    let (calls, retry_max) = (Arc::new(AtomicU32::new(0)), Arc::new(AtomicU32::new(0)));
    let rt = EngineRuntime::start(Box::new(Probe { calls: calls.clone(), retry_max: retry_max.clone(), loaded: false }), store.clone(), sink.clone());
    rt.load(LoadRequest { model_id: "m".into(), model_name: "M".into(), path: "/x".into(), expected_sha256: None });
    let wait = |f: &dyn Fn() -> bool| { for _ in 0..500 { if f() { return; } std::thread::sleep(std::time::Duration::from_millis(10)); } panic!("timed out"); };
    wait(&|| rt.is_loaded());
    let mut req = request(SUMMARY);
    req.chat_id = chat_id.clone();
    req.message_id = msg_id.clone();
    rt.generate(req);
    wait(&|| calls.load(Ordering::SeqCst) >= 2);
    assert!(rt.is_busy(), "the engine reports busy while the quiet retry generates");
    assert!(retry_max.load(Ordering::SeqCst) <= 512, "the retry is capped");
    rt.stop();
    wait(&|| sink.snapshot().iter().any(|e| matches!(e, EngineEvent::Stopped { .. } | EngineEvent::Complete { .. })));
    let events = sink.snapshot();
    assert!(events.iter().any(|e| matches!(e, EngineEvent::Stopped { .. })), "Stop is reported as stopped: {events:?}");
    assert!(!events.iter().any(|e| matches!(e, EngineEvent::Complete { .. })));
    let saved = store.get_chat(&chat_id).unwrap().unwrap();
    let answer = saved.messages.iter().find(|m| m.id == msg_id).unwrap();
    assert!(answer.stopped && !answer.complete);
    assert_ne!(answer.text, NO_ANSWER);
    assert_eq!(answer.text, "Sources: none.");
    drop(rt);
}


#[test]
fn a_two_sentence_pdf_summary_retries_and_removes_format_notes_without_losing_citations() {
    let q = "Summarize this PDF in two sentences";
    let req = request(q);
    let first = "Revenue rose 12% to $3.4 million [1]. Churn fell from 5% to 4% [1]. Supplier risk remains [2].\n\n**Note:** I used three sentences rather than the requested two.";
    let retry = retry_request(first, &refs(), &req).unwrap();
    assert!(retry.messages.last().unwrap().content.contains("exactly 2 complete sentences"));
    let clean = "Revenue rose 12% to $3.4 million and churn fell from 5% to 4% [1]. The report identifies supplier risk, but its impact is unknown [2].";
    let with_note = format!("{clean}\nNote: The summary above is exactly two sentences.");
    assert_eq!(final_reply(first, &refs(), &req, Some(&with_note)).as_deref(), Some(clean));
    assert_eq!(final_reply(&with_note, &refs(), &req, None).as_deref(), Some(clean));
    assert!(final_reply(first, &refs(), &req, Some(first)).unwrap().contains("did not produce the requested number"));
    assert_eq!(clean_format_notes("Note: A supplier remains unconfirmed [2].", q), "Note: A supplier remains unconfirmed [2].");
    assert_eq!(sentence_count("Dr. Lee reported $3.4 million. [1] The risk is unknown [2]."), 2);
}

#[test]
fn an_installed_summary_skill_retries_for_a_next_step_without_overriding_explicit_formats() {
    let mut req = request("Summarize this PDF");
    req.messages[0].content += "\n\n## Skill: plain-summary\nEnd with What to do next and a concrete action.";
    let answer = "Dev Patel takes over as treasurer in January [2].";
    let retry = retry_request(answer, &refs(), &req).unwrap();
    assert!(retry.messages.last().unwrap().content.contains("What to do next"));
    let with_action = format!("{answer}\n\n**What to do next**\n- Arrange the treasurer handover for January [2].");
    assert_eq!(final_reply(answer, &refs(), &req, Some(&with_action)).as_deref(), Some(with_action.as_str()));
    let mut json = request("Summarize this PDF as JSON only");
    json.messages[0].content.clone_from(&req.messages[0].content);
    assert!(retry_request(r#"{"summary":"Dev Patel takes over in January [2]."}"#, &refs(), &json).is_none());
}

#[test]
#[cfg(feature = "llama-engine")]
#[ignore = "Set HB_WP1_MODEL to the pinned Qwen2.5-3B fixture weights."]
fn native_pdf_summary_format_and_next_step() {
    use crate::engine::{Engine, EngineEvent, GenerateOutcome, LoadRequest, RecordingSink};
    const SHA: &str = "626b4a6678b86442240e33df819e00132d3ba7dddfe1cdc4fbb18e0a9615c62d";
    let path = std::env::var("HB_WP1_MODEL").unwrap();
    let stop = AtomicBool::new(false);
    let pdf = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../src/file-chat/fixtures/island-guide.pdf");
    let (_, pages, _) = extract::extract(&pdf, &stop, |_, _| {}).unwrap();
    assert_eq!(pages.len(), 2);
    let refs = pages.iter().enumerate().map(|(i, p)| Citation {
        number: i + 1, document_id: "island".into(), name: "island-guide.pdf".into(), location: format!("Page {}", p.number),
        page: p.number, start: 0, end: p.text.len(), quote: p.text.clone(),
        source_sha: hex::encode(Sha256::digest(fs::read(&pdf).unwrap())), used_sections: None, total_sections: None,
    }).collect::<Vec<_>>();
    assert!(refs[1].quote.contains("09:15"));
    let mut engine = crate::engine::llama::LlamaEngine::new();
    let loaded = engine.load(&LoadRequest {
        model_id: "fixture-3b".into(), model_name: "Qwen2.5-3B-Instruct".into(), path, expected_sha256: Some(SHA.into()),
    }, Arc::new(RecordingSink::default()), &stop).unwrap();
    println!("model_sha={SHA} device={:?} source_sha={}", loaded.device, refs[0].source_sha);
    let mut generate = |req: &GenerateRequest| {
        let sink = Arc::new(RecordingSink::default());
        let outcome = engine.generate(req, sink.clone(), &stop).unwrap();
        assert!(matches!(outcome, GenerateOutcome::Complete { .. }));
        sink.snapshot().into_iter().filter_map(|event| match event {
            EngineEvent::Token { text, .. } => Some(text), _ => None,
        }).collect::<String>()
    };
    for (question, use_skill) in [
        ("Summarize this PDF in two sentences. Include the ferry time.", false),
        ("Summarize this PDF for a traveler. Include the ferry time.", true),
    ] {
        let mut req = request(question);
        req.messages[1].content = prompt(question, &refs);
        req.max_tokens = 240;
        req.deterministic = true;
        if use_skill {
            req.messages[0].content += "\n\n## Skill: plain-summary\nEnd with What to do next and one concrete action supported by the file.";
        }
        let raw = generate(&req);
        let repair = retry_request(&raw, &refs, &req).map(|retry| generate(&retry));
        let answer = final_reply(&raw, &refs, &req, repair.as_deref()).unwrap_or(raw);
        println!("installed_skill={use_skill} retried={} answer={answer:?}", repair.is_some());
        assert!(answer.contains("09:15") && answer.contains("[2]"), "{answer:?}");
        assert!(follows_format(&answer, question, &req), "{answer:?}");
        assert!(!answer.contains("did not identify a next step") && !answer.contains("did not produce"), "{answer:?}");
    }
}

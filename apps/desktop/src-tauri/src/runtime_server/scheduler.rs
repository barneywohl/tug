//! Continuous batching over N parallel slots, one loaded model.
//!
//! One OS thread owns the model and its context (llama.cpp contexts are not
//! thread-safe to share). Every step it builds ONE batch: a single decode token
//! for every slot that is generating, then prompt chunks for slots that are
//! still reading their prompt, up to `n_batch` tokens. New requests join a free
//! slot between steps, so a long reply never blocks a short one.
//!
//! The model sits behind [`Backend`] so the scheduling rules (admission, slot
//! reuse, cancellation, idle unload, queue limits) are unit-tested with a fake
//! model and no native code.

use super::stop::{take_valid_utf8, StopText};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicU8, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub type Tok = i32;

/// One token placed in a batch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Item {
    pub token: Tok,
    pub pos: i32,
    pub slot: usize,
    pub logits: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Sampling {
    /// 0 = greedy.
    pub temperature: f32,
    pub top_p: f32,
    pub top_k: i32,
    pub seed: u32,
}

impl Default for Sampling {
    fn default() -> Self { Sampling { temperature: 0.7, top_p: 0.9, top_k: 40, seed: 0 } }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Prompt {
    /// Chat messages; the model's own chat template is applied. The second
    /// field is an explicit API thinking request (on/off), applied by the
    /// backend only for architectures that read it.
    Chat(Vec<crate::engine::GenMessage>, Option<bool>),
    /// Raw text completion.
    Text(String),
}

/// The loaded model as the scheduler sees it. Created and used only on the
/// scheduler thread, so it does not need to be `Send`.
pub trait Backend {
    fn slots(&self) -> usize;
    /// Context tokens each slot may use (prompt + reply).
    fn slot_ctx(&self) -> usize;
    fn n_batch(&self) -> usize;
    /// Tokenize; `budget` is the most prompt tokens allowed. A prompt that does
    /// not fit is an error (never silently truncated).
    fn tokenize(&self, prompt: &Prompt, budget: usize) -> Result<Vec<Tok>, String>;
    /// Forget everything in this slot and arm a fresh sampler.
    fn reset_slot(&mut self, slot: usize, sampling: &Sampling);
    fn decode(&mut self, items: &[Item]) -> Result<(), String>;
    /// Sample from the logits of batch row `row` for `slot`.
    fn sample(&mut self, slot: usize, row: i32) -> Tok;
    fn is_eog(&self, token: Tok) -> bool;
    fn piece(&self, token: Tok) -> Vec<u8>;
    /// Text of end-of-turn tokens; never shown to clients.
    fn end_markers(&self) -> Vec<String> { Vec::new() }
    /// Does this prompt end inside an open thinking block (a chat template
    /// that writes `<think>` before generation)? The reply then only closes it.
    fn opens_thinking(&self, _tokens: &[Tok]) -> bool { false }
}

/// Replayed to the client side before the reply when the prompt opened a
/// thinking block, so the reply splitter knows the first text is thinking.
pub const OPENED_THINKING: &str = "<think>";

pub type Loader = Box<dyn FnMut() -> Result<Box<dyn Backend>, String> + Send>;

/// What a client receives.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    Text(String),
    Done { finish: Finish, prompt_tokens: u32, completion_tokens: u32 },
    Error { status: u16, message: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Finish {
    Stop,
    Length,
}

impl Finish {
    pub fn as_str(self) -> &'static str { match self { Finish::Stop => "stop", Finish::Length => "length" } }
}

pub struct Job {
    pub prompt: Prompt,
    pub sampling: Sampling,
    /// None = until end of turn or the slot's context is full.
    pub max_tokens: Option<u32>,
    pub stop: Vec<String>,
    pub tx: tokio::sync::mpsc::UnboundedSender<Event>,
    /// Released (capacity returned) when the job is dropped.
    pub permit: Permit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum ModelState {
    /// Not in memory; the next request loads it.
    Idle = 0,
    Loading = 1,
    Ready = 2,
    Failed = 3,
}

impl ModelState {
    fn from_u8(v: u8) -> Self {
        match v { 1 => ModelState::Loading, 2 => ModelState::Ready, 3 => ModelState::Failed, _ => ModelState::Idle }
    }
    pub fn as_str(self) -> &'static str {
        match self { ModelState::Idle => "idle", ModelState::Loading => "loading", ModelState::Ready => "ok", ModelState::Failed => "error" }
    }
}

#[derive(Debug, Clone, Default, serde::Serialize, PartialEq)]
pub struct SlotView {
    pub id: usize,
    pub busy: bool,
    pub prompt_tokens: u32,
    pub generated_tokens: u32,
}

/// Counters shared with the HTTP side and the Settings status line.
pub struct Shared {
    state: AtomicU8,
    /// Requests admitted and not yet finished (waiting + in a slot).
    pub in_flight: AtomicU32,
    /// Requests currently in a slot.
    pub active: AtomicU32,
    /// Slots + waiting room; set again once the model's real slot count is known.
    pub capacity: AtomicU32,
    /// Waiting room beyond the slots (None = 4 per slot).
    queue: Option<u32>,
    pub slots_planned: AtomicU32,
    pub served: AtomicU64,
    pub tokens_out: AtomicU64,
    /// Exponential average job time, milliseconds (for Retry-After).
    pub avg_job_ms: AtomicU64,
    pub last_error: Mutex<Option<String>>,
    pub slots: Mutex<Vec<SlotView>>,
    pub stop: AtomicBool,
}

impl Shared {
    pub fn new(queue: Option<u32>, slots: u32) -> Arc<Self> {
        Arc::new(Shared {
            state: AtomicU8::new(ModelState::Idle as u8),
            in_flight: AtomicU32::new(0),
            active: AtomicU32::new(0),
            capacity: AtomicU32::new(Self::capacity_for(queue, slots)),
            queue,
            slots_planned: AtomicU32::new(slots),
            served: AtomicU64::new(0),
            tokens_out: AtomicU64::new(0),
            avg_job_ms: AtomicU64::new(0),
            last_error: Mutex::new(None),
            slots: Mutex::new(Vec::new()),
            stop: AtomicBool::new(false),
        })
    }
    pub fn capacity_for(queue: Option<u32>, slots: u32) -> u32 { slots + queue.unwrap_or(slots * 4) }
    fn set_slots(&self, slots: u32) {
        self.slots_planned.store(slots, Ordering::SeqCst);
        self.capacity.store(Self::capacity_for(self.queue, slots), Ordering::SeqCst);
    }
    pub fn state(&self) -> ModelState { ModelState::from_u8(self.state.load(Ordering::SeqCst)) }
    fn set_state(&self, s: ModelState) { self.state.store(s as u8, Ordering::SeqCst) }

    /// Reserve room for one request, or None when the queue is full.
    pub fn try_admit(self: &Arc<Self>) -> Option<Permit> {
        let mut cur = self.in_flight.load(Ordering::SeqCst);
        loop {
            if cur >= self.capacity.load(Ordering::SeqCst) { return None; }
            match self.in_flight.compare_exchange(cur, cur + 1, Ordering::SeqCst, Ordering::SeqCst) {
                Ok(_) => return Some(Permit(self.clone())),
                Err(now) => cur = now,
            }
        }
    }

    /// Seconds a rejected client should wait: about one average job, 1..=30.
    pub fn retry_after_secs(&self) -> u64 {
        let ms = self.avg_job_ms.load(Ordering::Relaxed);
        (ms.div_ceil(1000)).clamp(1, 30)
    }

    fn record_job(&self, started: Instant) {
        let ms = started.elapsed().as_millis() as u64;
        let old = self.avg_job_ms.load(Ordering::Relaxed);
        let new = if old == 0 { ms } else { (old * 4 + ms) / 5 };
        self.avg_job_ms.store(new, Ordering::Relaxed);
    }
}

pub struct Permit(Arc<Shared>);
impl Drop for Permit {
    fn drop(&mut self) { self.0.in_flight.fetch_sub(1, Ordering::SeqCst); }
}

pub struct Handle {
    pub shared: Arc<Shared>,
    tx: SyncSender<Job>,
    thread: Option<std::thread::JoinHandle<()>>,
}

/// Cloneable job sender for request handlers.
#[derive(Clone)]
pub struct Submitter {
    pub shared: Arc<Shared>,
    tx: SyncSender<Job>,
}

impl Submitter {
    /// Queue an admitted job. Admission is bounded by permits, so this only
    /// fails if the scheduler has stopped.
    pub fn submit(&self, job: Job) -> Result<(), Job> {
        match self.tx.try_send(job) {
            Ok(()) => Ok(()),
            Err(TrySendError::Full(j)) | Err(TrySendError::Disconnected(j)) => Err(j),
        }
    }
}

impl Handle {
    pub fn submitter(&self) -> Submitter { Submitter { shared: self.shared.clone(), tx: self.tx.clone() } }
    pub fn submit(&self, job: Job) -> Result<(), Job> { self.submitter().submit(job) }
    pub fn shutdown(&mut self) {
        self.shared.stop.store(true, Ordering::SeqCst);
        if let Some(t) = self.thread.take() { let _ = t.join(); }
    }
}

impl Drop for Handle {
    fn drop(&mut self) { self.shared.stop.store(true, Ordering::SeqCst); }
}

#[derive(Debug, Clone)]
pub struct SchedulerConfig {
    pub idle_unload: Option<Duration>,
    pub queue: Option<u32>,
    pub slots_hint: u32,
}

pub fn start(config: SchedulerConfig, loader: Loader) -> Handle {
    let shared = Shared::new(config.queue, config.slots_hint);
    // Admission is bounded by permits; the channel only needs to be larger.
    let (tx, rx) = std::sync::mpsc::sync_channel::<Job>(4096);
    let s = shared.clone();
    let thread = std::thread::Builder::new()
        .name("hb-runtime".into())
        .spawn(move || run(s, rx, loader, config.idle_unload))
        .expect("spawn runtime scheduler");
    Handle { shared, tx, thread: Some(thread) }
}

struct Active {
    job: Job,
    tokens: Vec<Tok>,
    /// Prompt tokens already in the KV cache.
    fed: usize,
    /// Next position in this slot's sequence.
    pos: i32,
    /// The last sampled token, fed in the next step.
    last: Option<Tok>,
    produced: u32,
    max_new: u32,
    bytes: Vec<u8>,
    stops: StopText,
    started: Instant,
    /// Batch row whose logits belong to this slot in the current step.
    row: Option<i32>,
}

fn run(shared: Arc<Shared>, rx: Receiver<Job>, mut loader: Loader, idle: Option<Duration>) {
    let mut backend: Option<Box<dyn Backend>> = None;
    let mut slots: Vec<Option<Active>> = Vec::new();
    let mut waiting: VecDeque<Job> = VecDeque::new();
    let mut last_work = Instant::now();
    loop {
        if shared.stop.load(Ordering::SeqCst) { break; }
        let busy = slots.iter().any(Option::is_some);
        // Block only when there is nothing to do.
        if !busy && waiting.is_empty() {
            match rx.recv_timeout(Duration::from_millis(200)) {
                Ok(job) => waiting.push_back(job),
                Err(RecvTimeoutError::Timeout) => {
                    if let (Some(limit), true) = (idle, backend.is_some()) {
                        if last_work.elapsed() >= limit {
                            // Keep-alive expired: give the memory back.
                            backend = None;
                            slots.clear();
                            publish_slots(&shared, &slots);
                            shared.set_state(ModelState::Idle);
                        }
                    }
                    continue;
                }
                Err(RecvTimeoutError::Disconnected) => break,
            }
        }
        while let Ok(job) = rx.try_recv() { waiting.push_back(job); }
        // A client that went away before its turn costs nothing.
        waiting.retain(|j| !j.tx.is_closed());

        if backend.is_none() && !waiting.is_empty() {
            shared.set_state(ModelState::Loading);
            match loader() {
                Ok(b) => {
                    slots = (0..b.slots()).map(|_| None).collect();
                    shared.set_slots(b.slots() as u32);
                    *shared.last_error.lock().unwrap() = None;
                    backend = Some(b);
                    shared.set_state(ModelState::Ready);
                }
                Err(reason) => {
                    *shared.last_error.lock().unwrap() = Some(reason.clone());
                    shared.set_state(ModelState::Failed);
                    for job in waiting.drain(..) {
                        let _ = job.tx.send(Event::Error { status: 503, message: format!("The model could not load: {reason}") });
                    }
                    continue;
                }
            }
        }
        let Some(model) = backend.as_mut() else { continue };
        last_work = Instant::now();

        // Admit waiting jobs into free slots.
        for slot in 0..slots.len() {
            if slots[slot].is_some() { continue; }
            let Some(job) = waiting.pop_front() else { break };
            if let Some(active) = admit(model.as_mut(), slot, job) { slots[slot] = Some(active); }
        }
        shared.active.store(slots.iter().filter(|s| s.is_some()).count() as u32, Ordering::SeqCst);

        // Drop slots whose client disconnected (stream closed mid-reply).
        for s in slots.iter_mut() {
            if s.as_ref().is_some_and(|a| a.job.tx.is_closed()) { *s = None; }
        }

        // Build one batch: decode tokens first (one per generating slot), then
        // prompt chunks with the remaining room.
        let n_batch = model.n_batch().max(1);
        let mut items: Vec<Item> = Vec::with_capacity(n_batch);
        for (slot, s) in slots.iter_mut().enumerate() {
            let Some(a) = s.as_mut() else { continue };
            a.row = None;
            if let Some(tok) = a.last {
                a.row = Some(items.len() as i32);
                items.push(Item { token: tok, pos: a.pos, slot, logits: true });
            }
        }
        for (slot, s) in slots.iter_mut().enumerate() {
            let Some(a) = s.as_mut() else { continue };
            if a.last.is_some() || a.fed >= a.tokens.len() { continue; }
            let room = n_batch.saturating_sub(items.len());
            if room == 0 { break; }
            let take = room.min(a.tokens.len() - a.fed);
            for i in 0..take {
                let last = a.fed + i + 1 == a.tokens.len();
                if last { a.row = Some(items.len() as i32); }
                items.push(Item { token: a.tokens[a.fed + i], pos: a.pos, slot, logits: last });
                a.pos += 1;
            }
            a.fed += take;
        }
        if items.is_empty() { publish_slots(&shared, &slots); continue; }

        if let Err(reason) = model.decode(&items) {
            // Every slot in this batch shares the failure; free them all.
            for s in slots.iter_mut() {
                if let Some(a) = s.take() {
                    let _ = a.job.tx.send(Event::Error { status: 500, message: format!("The model stopped: {reason}") });
                }
            }
            *shared.last_error.lock().unwrap() = Some(reason);
            publish_slots(&shared, &slots);
            continue;
        }
        // Positions advance for decode tokens once they are in the cache.
        for s in slots.iter_mut().flatten() {
            if s.last.take().is_some() { s.pos += 1; }
        }

        let slot_ctx = model.slot_ctx() as i32;
        for (slot, s) in slots.iter_mut().enumerate() {
            let Some(a) = s.as_mut() else { continue };
            let Some(row) = a.row else { continue };
            let token = model.sample(slot, row);
            let done = if model.is_eog(token) {
                Some(Finish::Stop)
            } else {
                a.produced += 1;
                shared.tokens_out.fetch_add(1, Ordering::Relaxed);
                a.bytes.extend_from_slice(&model.piece(token));
                if let Some(text) = take_valid_utf8(&mut a.bytes) {
                    let out = a.stops.push(&text);
                    if !out.is_empty() { let _ = a.job.tx.send(Event::Text(out)); }
                }
                if a.stops.stopped {
                    Some(Finish::Stop)
                } else if a.produced >= a.max_new || a.pos + 1 >= slot_ctx {
                    Some(Finish::Length)
                } else {
                    a.last = Some(token);
                    None
                }
            };
            if let Some(finish) = done {
                let mut a = s.take().unwrap();
                if !a.bytes.is_empty() {
                    let tail = String::from_utf8_lossy(&a.bytes).to_string();
                    let out = a.stops.push(&tail);
                    if !out.is_empty() { let _ = a.job.tx.send(Event::Text(out)); }
                }
                if !a.stops.stopped {
                    let out = a.stops.flush();
                    if !out.is_empty() { let _ = a.job.tx.send(Event::Text(out)); }
                }
                shared.served.fetch_add(1, Ordering::Relaxed);
                shared.record_job(a.started);
                let _ = a.job.tx.send(Event::Done { finish, prompt_tokens: a.tokens.len() as u32, completion_tokens: a.produced });
            }
        }
        shared.active.store(slots.iter().filter(|s| s.is_some()).count() as u32, Ordering::SeqCst);
        publish_slots(&shared, &slots);
    }
    // Shutdown: tell everyone still waiting.
    for s in slots.iter_mut() {
        if let Some(a) = s.take() { let _ = a.job.tx.send(Event::Error { status: 503, message: "The local server stopped.".into() }); }
    }
    for job in waiting.drain(..) { let _ = job.tx.send(Event::Error { status: 503, message: "The local server stopped.".into() }); }
    shared.set_state(ModelState::Idle);
}

fn admit(model: &mut dyn Backend, slot: usize, job: Job) -> Option<Active> {
    let slot_ctx = model.slot_ctx();
    // Keep room for at least a short reply (or the requested one if it fits).
    let reserve = job.max_tokens.map(|m| m as usize).unwrap_or(0).clamp(16, slot_ctx / 2);
    let budget = slot_ctx.saturating_sub(reserve).max(1);
    let tokens = match model.tokenize(&job.prompt, budget) {
        Ok(t) if !t.is_empty() => t,
        Ok(_) => { let _ = job.tx.send(Event::Error { status: 400, message: "The prompt is empty.".into() }); return None; }
        Err(message) => { let _ = job.tx.send(Event::Error { status: 400, message }); return None; }
    };
    if model.opens_thinking(&tokens) { let _ = job.tx.send(Event::Text(OPENED_THINKING.into())); }
    let room = slot_ctx.saturating_sub(tokens.len() + 1) as u32;
    let max_new = job.max_tokens.map_or(room, |m| m.min(room)).max(1);
    model.reset_slot(slot, &job.sampling);
    let mut markers = model.end_markers();
    markers.extend(job.stop.iter().filter(|s| !s.is_empty()).cloned());
    Some(Active {
        stops: StopText::new(markers),
        tokens,
        fed: 0,
        pos: 0,
        last: None,
        produced: 0,
        max_new,
        bytes: Vec::new(),
        started: Instant::now(),
        row: None,
        job,
    })
}

fn publish_slots(shared: &Shared, slots: &[Option<Active>]) {
    let view: Vec<SlotView> = slots.iter().enumerate().map(|(id, s)| match s {
        Some(a) => SlotView { id, busy: true, prompt_tokens: a.tokens.len() as u32, generated_tokens: a.produced },
        None => SlotView { id, busy: false, ..Default::default() },
    }).collect();
    *shared.slots.lock().unwrap() = view;
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Deterministic fake: each prompt char is a token; replies count up
    /// from the prompt length and end with EOG after `reply_len` tokens.
    pub struct Fake {
        pub slots: usize,
        pub slot_ctx: usize,
        pub n_batch: usize,
        pub reply_len: usize,
        pub step_delay: Duration,
        pub log: Arc<Mutex<Vec<usize>>>,
        produced: Vec<usize>,
        /// Fixed reply bytes (one per token) instead of counting letters.
        pub script: Option<Vec<u8>>,
    }
    pub const EOG: Tok = -1;

    impl Fake {
        pub fn new(slots: usize, reply_len: usize, step_delay: Duration) -> Self {
            Fake { slots, slot_ctx: 256, n_batch: 64, reply_len, step_delay, log: Arc::default(), produced: vec![0; slots], script: None }
        }
        pub fn scripted(slots: usize, reply: &str) -> Self {
            Fake { script: Some(reply.as_bytes().to_vec()), ..Fake::new(slots, reply.len(), Duration::ZERO) }
        }
    }

    impl Backend for Fake {
        fn slots(&self) -> usize { self.slots }
        fn slot_ctx(&self) -> usize { self.slot_ctx }
        fn n_batch(&self) -> usize { self.n_batch }
        fn tokenize(&self, prompt: &Prompt, budget: usize) -> Result<Vec<Tok>, String> {
            let text = match prompt { Prompt::Text(t) => t.clone(), Prompt::Chat(m, _) => m.iter().map(|m| m.content.as_str()).collect() };
            if text.len() > budget { return Err("too long".into()); }
            Ok(text.bytes().map(|b| b as Tok).collect())
        }
        fn reset_slot(&mut self, slot: usize, _: &Sampling) { self.produced[slot] = 0; }
        fn decode(&mut self, items: &[Item]) -> Result<(), String> {
            let mut seen: Vec<usize> = items.iter().map(|i| i.slot).collect();
            seen.dedup();
            self.log.lock().unwrap().push(seen.len());
            std::thread::sleep(self.step_delay);
            Ok(())
        }
        fn sample(&mut self, slot: usize, _: i32) -> Tok {
            self.produced[slot] += 1;
            if self.produced[slot] > self.reply_len { return EOG; }
            match &self.script {
                Some(bytes) => bytes[self.produced[slot] - 1] as Tok,
                None => b'a' as Tok + (self.produced[slot] % 26) as Tok - 1,
            }
        }
        fn opens_thinking(&self, tokens: &[Tok]) -> bool {
            let bytes: Vec<u8> = tokens.iter().map(|t| *t as u8).collect();
            bytes.ends_with(b"<think>\n")
        }
        fn is_eog(&self, t: Tok) -> bool { t == EOG }
        fn piece(&self, t: Tok) -> Vec<u8> { vec![t as u8] }
    }

    fn job(shared: &Arc<Shared>, prompt: &str, max: Option<u32>) -> (Job, tokio::sync::mpsc::UnboundedReceiver<Event>) {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let permit = shared.try_admit().expect("capacity");
        (Job { prompt: Prompt::Text(prompt.into()), sampling: Sampling::default(), max_tokens: max, stop: vec![], tx, permit }, rx)
    }

    fn collect(mut rx: tokio::sync::mpsc::UnboundedReceiver<Event>) -> (String, Event) {
        let mut text = String::new();
        loop {
            match rx.blocking_recv().expect("event") {
                Event::Text(t) => text.push_str(&t),
                other => return (text, other),
            }
        }
    }

    fn sched(fake: Fake, queue: u32, idle: Option<Duration>) -> (Handle, Arc<AtomicU32>) {
        let loads = Arc::new(AtomicU32::new(0));
        let l = loads.clone();
        let mut fake = Some(fake);
        let (slots, reply, delay) = { let f = fake.as_ref().unwrap(); (f.slots, f.reply_len, f.step_delay) };
        let loader: Loader = Box::new(move || {
            l.fetch_add(1, Ordering::SeqCst);
            Ok(Box::new(fake.take().unwrap_or_else(|| Fake::new(slots, reply, delay))) as Box<dyn Backend>)
        });
        (start(SchedulerConfig { idle_unload: idle, queue: Some(queue), slots_hint: slots as u32 }, loader), loads)
    }

    #[test]
    fn template_opened_thinking_is_announced_before_the_reply() {
        let (h, _) = sched(Fake::scripted(1, "x</think>y"), 4, None);
        let (j, rx) = job(&h.shared, "q <think>\n", None);
        h.submit(j).ok().unwrap();
        let (text, done) = collect(rx);
        assert_eq!(text, "<think>x</think>y");
        assert!(matches!(done, Event::Done { completion_tokens: 10, .. }), "{done:?}");
        let (j, rx) = job(&h.shared, "plain", None);
        h.submit(j).ok().unwrap();
        assert_eq!(collect(rx).0, "x</think>y");
    }

    #[test]
    fn replies_end_at_eog_with_usage() {
        let (h, _) = sched(Fake::new(2, 5, Duration::ZERO), 4, None);
        let (j, rx) = job(&h.shared, "hello", None);
        h.submit(j).ok().unwrap();
        let (text, done) = collect(rx);
        assert_eq!(text, "abcde");
        assert_eq!(done, Event::Done { finish: Finish::Stop, prompt_tokens: 5, completion_tokens: 5 });
        assert_eq!(h.shared.state(), ModelState::Ready);
    }

    #[test]
    fn max_tokens_finishes_with_length() {
        let (h, _) = sched(Fake::new(1, 50, Duration::ZERO), 2, None);
        let (j, rx) = job(&h.shared, "hi", Some(3));
        h.submit(j).ok().unwrap();
        let (text, done) = collect(rx);
        assert_eq!(text, "abc");
        assert!(matches!(done, Event::Done { finish: Finish::Length, completion_tokens: 3, .. }));
    }

    #[test]
    fn slots_decode_together_in_one_batch() {
        let fake = Fake::new(4, 20, Duration::from_millis(2));
        let log = fake.log.clone();
        let (h, loads) = sched(fake, 8, None);
        let rxs: Vec<_> = (0..4).map(|i| { let (j, rx) = job(&h.shared, &format!("p{i}"), None); h.submit(j).ok().unwrap(); rx }).collect();
        for rx in rxs { let (t, _) = collect(rx); assert_eq!(t.len(), 20); }
        // Continuous batching: some step carried all four sequences at once.
        assert!(log.lock().unwrap().iter().any(|&n| n == 4), "{:?}", log.lock().unwrap());
        assert_eq!(loads.load(Ordering::SeqCst), 1, "one model load serves every slot");
    }

    #[test]
    fn more_jobs_than_slots_wait_then_all_finish() {
        let (h, _) = sched(Fake::new(2, 8, Duration::from_millis(1)), 8, None);
        let rxs: Vec<_> = (0..8).map(|_| { let (j, rx) = job(&h.shared, "x", None); h.submit(j).ok().unwrap(); rx }).collect();
        for rx in rxs { assert!(matches!(collect(rx).1, Event::Done { .. })); }
        assert_eq!(h.shared.served.load(Ordering::SeqCst), 8);
        // Every permit is returned.
        let t = Instant::now();
        while h.shared.in_flight.load(Ordering::SeqCst) != 0 && t.elapsed() < Duration::from_secs(2) { std::thread::yield_now(); }
        assert_eq!(h.shared.in_flight.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn capacity_is_a_hard_bound() {
        let shared = Shared::new(Some(2), 1);
        let held: Vec<_> = (0..3).map(|_| shared.try_admit().unwrap()).collect();
        assert!(shared.try_admit().is_none());
        drop(held);
        assert!(shared.try_admit().is_some());
        assert_eq!(shared.retry_after_secs(), 1);
        shared.avg_job_ms.store(4500, Ordering::SeqCst);
        assert_eq!(shared.retry_after_secs(), 5);
        shared.avg_job_ms.store(400_000, Ordering::SeqCst);
        assert_eq!(shared.retry_after_secs(), 30);
    }

    #[test]
    fn too_long_prompt_is_a_400_not_a_truncation() {
        let mut fake = Fake::new(1, 4, Duration::ZERO);
        fake.slot_ctx = 32;
        let (h, _) = sched(fake, 2, None);
        let (j, rx) = job(&h.shared, &"z".repeat(40), None);
        h.submit(j).ok().unwrap();
        assert!(matches!(collect(rx).1, Event::Error { status: 400, .. }));
    }

    #[test]
    fn disconnected_client_frees_its_slot() {
        let (h, _) = sched(Fake::new(1, 10_000, Duration::from_millis(1)), 4, None);
        let (j, rx) = job(&h.shared, "long", None);
        h.submit(j).ok().unwrap();
        let t = Instant::now();
        while h.shared.active.load(Ordering::SeqCst) == 0 && t.elapsed() < Duration::from_secs(2) { std::thread::yield_now(); }
        drop(rx);
        let (j2, rx2) = job(&h.shared, "next", Some(2));
        h.submit(j2).ok().unwrap();
        assert!(matches!(collect(rx2).1, Event::Done { .. }), "the single slot was reused");
    }

    #[test]
    fn idle_timer_unloads_and_next_request_reloads() {
        let (h, loads) = sched(Fake::new(1, 2, Duration::ZERO), 2, Some(Duration::from_millis(50)));
        let (j, rx) = job(&h.shared, "a", None);
        h.submit(j).ok().unwrap();
        collect(rx);
        let t = Instant::now();
        while h.shared.state() != ModelState::Idle && t.elapsed() < Duration::from_secs(3) { std::thread::sleep(Duration::from_millis(20)); }
        assert_eq!(h.shared.state(), ModelState::Idle);
        let (j, rx) = job(&h.shared, "b", None);
        h.submit(j).ok().unwrap();
        assert!(matches!(collect(rx).1, Event::Done { .. }));
        assert_eq!(loads.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn failed_load_answers_503_and_retries_next_time() {
        let mut first = true;
        let loader: Loader = Box::new(move || {
            if std::mem::take(&mut first) { Err("no memory".into()) } else { Ok(Box::new(Fake::new(1, 1, Duration::ZERO)) as Box<dyn Backend>) }
        });
        let h = start(SchedulerConfig { idle_unload: None, queue: Some(1), slots_hint: 1 }, loader);
        let (j, rx) = job(&h.shared, "a", None);
        h.submit(j).ok().unwrap();
        assert!(matches!(collect(rx).1, Event::Error { status: 503, .. }));
        assert_eq!(h.shared.state(), ModelState::Failed);
        let (j, rx) = job(&h.shared, "a", None);
        h.submit(j).ok().unwrap();
        assert!(matches!(collect(rx).1, Event::Done { .. }));
    }

    #[test]
    fn stop_strings_end_the_reply_and_are_not_shown() {
        let (h, _) = sched(Fake::new(1, 10, Duration::ZERO), 2, None);
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let permit = h.shared.try_admit().unwrap();
        h.submit(Job { prompt: Prompt::Text("q".into()), sampling: Sampling::default(), max_tokens: None, stop: vec!["de".into()], tx, permit }).ok().unwrap();
        let (text, done) = collect(rx);
        assert_eq!(text, "abc");
        assert!(matches!(done, Event::Done { finish: Finish::Stop, .. }));
    }
}

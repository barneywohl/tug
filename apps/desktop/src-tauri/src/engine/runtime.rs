//! The engine runtime: one thread owns the `Engine`; commands arrive over a
//! channel; events leave through an `EngineSink` (the Tauri window in the
//! app, a recorder in tests).
//!
//! This is where the two binding W3 contracts are enforced, engine-agnostic:
//! - **persist-before-complete** (handoff §6.3): the answer text is written to
//!   the chat store and `fsync`ed BEFORE `Complete`/`Stopped` is emitted —
//!   `persisted: true` in the event is a statement about the disk, not a hope;
//! - **Ready only after a real load** (§2.1): the runtime, not the engine,
//!   emits `Ready`, and only from a returned `Loaded`.
//!
//! Also here: the memory-pressure monitor (L-W3-26 / C-C1 quiet row) —
//! measured from the OS every few seconds while a model is loaded, with
//! hysteresis so the row never flickers (W18 build spec).

use super::*;
use crate::store::{Chat, ChatMessage, Store};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Mutex;
use std::thread::JoinHandle;
use std::time::Duration;

pub(crate) type ApiGuard = Arc<dyn Fn() -> bool + Send + Sync>;

struct ApiGenerate {
    guard: Option<ApiGuard>,
    expected_model: Option<String>,
    stop_epoch: Option<u64>,
    req: GenerateRequest,
    token_tx: Option<std::sync::mpsc::Sender<String>>,
    done_tx: std::sync::mpsc::Sender<ApiGenerateDone>,
}

pub(crate) struct ApiGenerateDone {
    pub(crate) outcome: Result<GenerateOutcome, EngineError>,
    pub(crate) text: String,
}

enum Cmd {
    Load(LoadRequest,Arc<AtomicBool>),
    // The queued command owns the quit guard until persistence and terminal events finish.
    Generate(GenerateRequest, crate::work_guard::Reply),
    /// OpenAI-compatible loopback: no chat persistence, optional per-token stream.
    GenerateApi(ApiGenerate),
    /// The optional ack is sent after the model is released and `Unloaded` emitted.
    Unload(Option<Sender<()>>),
    Shutdown,
}

pub struct EngineRuntime {
    tx: Sender<Cmd>,
    status: Arc<Mutex<EngineStatus>>,
    stop: Arc<AtomicBool>,
    user_stop_epoch: Arc<AtomicU64>,
    cancel: Mutex<Arc<AtomicBool>>,
    busy: Arc<AtomicBool>,
    loaded_flag: Arc<AtomicBool>,
    verified_binding: Arc<Mutex<Option<(String, String)>>>,
    /// The model a Load is queued or running for. A second `load` of the SAME
    /// model while that one is pending is a no-op: the pending load's `Ready`
    /// answers both callers. (Without this, two callers — e.g. the Library
    /// `Chat` tap and the chat screen's resume — queued two loads; the first
    /// `Ready` enabled the composer while the second load had already cleared
    /// `loaded`, so the first message was rejected. P1-15 finding.)
    pending_load: Arc<Mutex<Option<String>>>,
    /// Cancel clears intent immediately, but queued/running loads keep using
    /// model bytes until the worker completes cancellation and unload cleanup.
    outstanding_loads: Arc<AtomicUsize>,
    file_maintenance: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
    monitor: Option<JoinHandle<()>>,
    shutdown: Arc<AtomicBool>,
}

pub struct FileMaintenance(Arc<AtomicBool>);
impl Drop for FileMaintenance { fn drop(&mut self) { self.0.store(false, Ordering::SeqCst); } }

/// Fallback memory-pressure thresholds (fractions of total memory). Enter below
/// 8 % available, clear above 15 % — hysteresis, no flicker.
pub const PRESSURE_ENTER: f64 = 0.08;
pub const PRESSURE_CLEAR: f64 = 0.15;
// The row (58, Winner 2026-09-30) says "Replies are slow because this Mac is short on
// memory." It names no model, so it rests on OS pressure while a model is loaded.
// On macOS the kernel's normal/warn/critical signal is authoritative; available
// bytes are only a display estimate. Other OSes (or a failed sysctl) use the ratio.


impl EngineRuntime {
    pub fn start(engine: Box<dyn Engine>, store: Store, sink: Arc<dyn EngineSink>) -> Self {
        let (tx, rx) = channel::<Cmd>();
        let status = Arc::new(Mutex::new(engine.status()));
        let stop = Arc::new(AtomicBool::new(false));
        let user_stop_epoch = Arc::new(AtomicU64::new(0));
        let cancel = Arc::new(AtomicBool::new(false));
        let busy = Arc::new(AtomicBool::new(false));
        let loaded_flag = Arc::new(AtomicBool::new(false));
        let verified_binding = Arc::new(Mutex::new(None));
        let pending_load: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
        let outstanding_loads = Arc::new(AtomicUsize::new(0));
        let shutdown = Arc::new(AtomicBool::new(false));

        let worker = {
            let status = status.clone();
            let stop = stop.clone();
            let user_stop_epoch = user_stop_epoch.clone();
            let busy = busy.clone();
            let loaded_flag = loaded_flag.clone();
            let verified_binding = verified_binding.clone();
            let pending_load = pending_load.clone();
            let outstanding_loads = outstanding_loads.clone();
            let shutdown = shutdown.clone();
            let sink = sink.clone();
            std::thread::Builder::new()
                .name("hb-engine".into())
                .spawn(move || {
                    worker_loop(engine, store, sink, rx, status, stop, busy, loaded_flag, pending_load, outstanding_loads, shutdown, verified_binding, user_stop_epoch)
                })
                .expect("engine thread")
        };

        let monitor = {
            let sink = sink.clone();
            let loaded_flag = loaded_flag.clone();
            let shutdown = shutdown.clone();
            std::thread::Builder::new()
                .name("hb-memory-monitor".into())
                .spawn(move || monitor_loop(sink, loaded_flag, shutdown))
                .expect("monitor thread")
        };

        EngineRuntime {
            tx,
            status,
            stop,
            user_stop_epoch,
            cancel:Mutex::new(cancel),
            busy,
            loaded_flag,
            verified_binding,
            pending_load,
            outstanding_loads,
            file_maintenance: Arc::new(AtomicBool::new(false)),
            worker: Some(worker),
            monitor: Some(monitor),
            shutdown,
        }
    }

    /// Queue a load. Returns false (and queues nothing) when a load of the same
    /// model is already queued or running — its `Ready` will arrive once.
    pub fn load(&self, req: LoadRequest) -> bool {
        self.load_owned(req).is_some()
    }

    /// A caller may cancel only this accepted load, even after a later load starts.
    pub(crate) fn load_owned(&self, req: LoadRequest) -> Option<Arc<AtomicBool>> {
        self.load_owned_inner(req, false)
    }

    /// Speculation cannot replace loaded weights, queued work or a foreground load.
    pub(crate) fn prewarm_owned(&self, req: LoadRequest) -> Option<Arc<AtomicBool>> {
        self.load_owned_inner(req, true)
    }

    fn load_owned_inner(&self, req: LoadRequest, only_idle: bool) -> Option<Arc<AtomicBool>> {
        let mut pending=self.pending_load.lock().unwrap();
        if only_idle && (pending.is_some() || self.outstanding_loads.load(Ordering::SeqCst) != 0
            || self.is_loaded() || self.is_busy()
            || matches!(self.status().state, EngineStateKind::Ready | EngineStateKind::Generating | EngineStateKind::Loading)) { return None; }
        if self.file_maintenance.load(Ordering::SeqCst) { return None; }
        if pending.as_deref()==Some(req.model_id.as_str()){return None;}
        let mut current=self.cancel.lock().unwrap();
        // A new request cancels the old request's own immutable token. Never
        // reset that token: a queued old load may not have registered yet.
        current.store(true,Ordering::SeqCst);

        let next=Arc::new(AtomicBool::new(false));
        *current=next.clone();*pending=Some(req.model_id.clone());
        self.outstanding_loads.fetch_add(1, Ordering::SeqCst);
        if self.tx.send(Cmd::Load(req,next.clone())).is_err() {
            self.outstanding_loads.fetch_sub(1, Ordering::SeqCst);
            *pending = None;
            return None;
        }
        Some(next)
    }

    pub(crate) fn cancel_owned_load(&self, token: &Arc<AtomicBool>) {
        let mut pending = self.pending_load.lock().unwrap();
        let current = self.cancel.lock().unwrap();
        token.store(true, Ordering::SeqCst);
        if Arc::ptr_eq(&current, token) { *pending = None; }
    }

    pub fn generate(&self, req: GenerateRequest) {
        self.stop.store(false, Ordering::SeqCst);
        let _ = self.tx.send(Cmd::Generate(req, crate::work_guard::reply_in_flight()));
    }

    /// Queue an API completion (does not block). Pair with [`wait_generate_api`].
    pub fn begin_generate_api(
        &self,
        messages: Vec<GenMessage>,
        max_tokens: u32,
        stream: bool,
    ) -> Result<
        (
            Option<std::sync::mpsc::Receiver<String>>,
            std::sync::mpsc::Receiver<ApiGenerateDone>,
        ),
        EngineError,
    > {
        self.begin_generate_api_inner(messages, max_tokens, stream, None, None)
    }

    /// A Team-owned local turn is pinned to this immutable load/cancel token.
    pub(crate) fn begin_generate_api_guarded(&self, messages: Vec<GenMessage>, max_tokens: u32, model: String, digest: String, guard: ApiGuard) -> Result<(Option<Receiver<String>>, Receiver<ApiGenerateDone>), EngineError> {
        self.begin_generate_api_guarded_stream(messages, max_tokens, model, digest, guard, false)
    }

    pub(crate) fn begin_generate_api_guarded_stream(&self, messages: Vec<GenMessage>, max_tokens: u32, model: String, digest: String, guard: ApiGuard, stream: bool) -> Result<(Option<Receiver<String>>, Receiver<ApiGenerateDone>), EngineError> {
        let pending = self.pending_load.lock().unwrap();
        if pending.is_some() || self.outstanding_loads.load(Ordering::SeqCst) != 0 || self.verified_binding.lock().unwrap().as_ref() != Some(&(model.clone(), digest)) { return Err(EngineError::NotLoaded); }
        if self.status().model_id.as_deref() != Some(model.as_str()) { return Err(EngineError::NotLoaded); }
        let epoch = self.cancel.lock().unwrap().clone();
        let bound: ApiGuard = Arc::new(move || !epoch.load(Ordering::SeqCst) && guard());
        if !bound() { return Err(EngineError::NotLoaded); }
        self.begin_generate_api_inner(messages, max_tokens, stream, Some(model), Some(bound))
    }

    fn begin_generate_api_inner(&self, messages: Vec<GenMessage>, max_tokens: u32, stream: bool, expected_model: Option<String>, guard: Option<ApiGuard>) -> Result<(Option<Receiver<String>>, Receiver<ApiGenerateDone>), EngineError> {
        if !self.is_loaded() {
            return Err(EngineError::NotLoaded);
        }
        // API jobs share the engine's Stop/Unload/exit signal, just like chats.
        // Clear a previous stop only when a new request is accepted.
        let stop_epoch = guard.as_ref().map(|_| self.user_stop_epoch.load(Ordering::SeqCst));
        if guard.is_none() { self.stop.store(false, Ordering::SeqCst); }
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        let stream_rx = if stream {
            let (stream_tx, stream_rx) = std::sync::mpsc::channel::<String>();
            let req = GenerateRequest { images: vec![], local_only: guard.is_some(),
                chat_id: format!("local-api-{}", crate::store::new_id()),
                message_id: crate::store::new_id(),
                messages,
                max_tokens,
                deterministic: false,
            };
            let _ = self.tx.send(Cmd::GenerateApi(ApiGenerate {
                guard, expected_model, stop_epoch, req,
                token_tx: Some(stream_tx),
                done_tx,
            }));
            Some(stream_rx)
        } else {
            let req = GenerateRequest { images: vec![], local_only: guard.is_some(),
                chat_id: format!("local-api-{}", crate::store::new_id()),
                message_id: crate::store::new_id(),
                messages,
                max_tokens,
                deterministic: false,
            };
            let _ = self.tx.send(Cmd::GenerateApi(ApiGenerate {
                guard, expected_model, stop_epoch, req,
                token_tx: None,
                done_tx,
            }));
            None
        };
        Ok((stream_rx, done_rx))
    }

    /// Wait for a [`begin_generate_api`] job. Safe to call without holding any outer lock.
    pub fn wait_generate_api(
        stream_rx: Option<std::sync::mpsc::Receiver<String>>,
        done_rx: std::sync::mpsc::Receiver<ApiGenerateDone>,
        mut on_token: Option<&mut dyn FnMut(&str)>,
    ) -> Result<(GenerateOutcome, String), EngineError> {
        let stream_rx = stream_rx;
        loop {
            if let Some(rx) = stream_rx.as_ref() {
                while let Ok(piece) = rx.try_recv() {
                    if let Some(f) = on_token.as_mut() {
                        f(&piece);
                    }
                }
            }
            match done_rx.try_recv() {
                Ok(done) => {
                    if let Some(rx) = stream_rx.as_ref() {
                        while let Ok(piece) = rx.try_recv() {
                            if let Some(f) = on_token.as_mut() {
                                f(&piece);
                            }
                        }
                    }
                    return done.outcome.map(|o| (o, done.text));
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    std::thread::sleep(Duration::from_millis(2));
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    return Err(EngineError::Crashed {
                        reason: "engine stopped".into(),
                        oom: false,
                    });
                }
            }
        }
    }

    /// Blocking API completion for the loopback OpenAI surface. Queued behind any
    /// in-flight chat or API generation (concurrency 1).
    pub fn generate_api(
        &self,
        messages: Vec<GenMessage>,
        max_tokens: u32,
        on_token: Option<&mut dyn FnMut(&str)>,
    ) -> Result<(GenerateOutcome, String), EngineError> {
        let (stream_rx, done_rx) =
            self.begin_generate_api(messages, max_tokens, on_token.is_some())?;
        Self::wait_generate_api(stream_rx, done_rx, on_token)
    }

    /// Stop pressed: the partial stays (L-W3-08). Takes effect between tokens.
    pub fn stop(&self) {
        self.user_stop_epoch.fetch_add(1, Ordering::SeqCst);
        self.stop.store(true, Ordering::SeqCst);
    }

    /// Cancel a load in flight (W2 quiet `Cancel`).
    pub fn cancel_load(&self) {
        let mut pending=self.pending_load.lock().unwrap();
        let current=self.cancel.lock().unwrap();
        // Latch before sender cancellation. Registration checks this same
        // per-request token, including when Cancel beats registration.
        current.store(true,Ordering::SeqCst);

        *pending=None;
    }

    /// Fire-and-forget unload (quit paths and older callers).
    pub fn unload(&self) {
        self.request_unload(None);
    }

    /// Start an unload and return its acknowledgement. A running generation is
    /// stopped and a pending load is cancelled first, exactly like `unload`.
    pub fn begin_unload_wait(&self) -> Receiver<()> {
        let (ack, done) = channel();
        self.request_unload(Some(ack));
        done
    }

    /// Unload and wait until the worker has released the model.
    pub fn unload_and_wait(&self, timeout: Duration) -> Result<(), &'static str> {
        wait_unload_ack(self.begin_unload_wait(), timeout)
    }

    /// Bind both the target check and queue admission to the load lock.
    fn begin_target_unload_wait(&self, target: &str) -> Result<Option<Receiver<()>>, &'static str> {
        let mut pending = self.pending_load.lock().unwrap();
        let status = self.status();
        let active = status.model_id.as_deref()
            .filter(|_| self.is_loaded() || status.state == EngineStateKind::Loading);
        let has_target = active == Some(target) || pending.as_deref() == Some(target);
        if !has_target { return Ok(None); }
        if active.is_some_and(|id| id != target) || pending.as_deref().is_some_and(|id| id != target) {
            return Err(MODEL_LOADED);
        }
        let (ack, done) = channel();
        self.queue_unload(&mut pending, Some(ack));
        Ok(Some(done))
    }

    fn request_unload(&self, ack: Option<Sender<()>>) {
        let mut pending = self.pending_load.lock().unwrap();
        self.queue_unload(&mut pending, ack);
    }

    fn queue_unload(&self, pending: &mut Option<String>, ack: Option<Sender<()>>) {
        let current=self.cancel.lock().unwrap();
        self.user_stop_epoch.fetch_add(1, Ordering::SeqCst);
        self.stop.store(true,Ordering::SeqCst);current.store(true,Ordering::SeqCst);

        *pending=None;
        let _=self.tx.send(Cmd::Unload(ack));
    }

    pub fn status(&self) -> EngineStatus {
        let mut s = self.status.lock().unwrap().clone();
        if self.busy.load(Ordering::SeqCst) && s.state == EngineStateKind::Ready {
            s.state = EngineStateKind::Generating;
        }
        s
    }

    pub fn has_model_or_load(&self) -> bool {
        let _pending = self.pending_load.lock().unwrap();
        self.outstanding_loads.load(Ordering::SeqCst) != 0 || self.is_loaded()
    }

    pub fn begin_file_maintenance(&self) -> Result<FileMaintenance, ()> {
        let pending = self.pending_load.lock().unwrap();
        if pending.is_some() || self.outstanding_loads.load(Ordering::SeqCst) != 0
            || self.is_loaded() || self.file_maintenance.swap(true, Ordering::SeqCst) { return Err(()); }
        Ok(FileMaintenance(self.file_maintenance.clone()))
    }

    pub(crate) fn verified_binding(&self) -> Option<(String, String)> {
        let pending = self.pending_load.lock().ok()?;
        if pending.is_some() || self.outstanding_loads.load(Ordering::SeqCst) != 0 || !self.is_loaded() || self.cancel.lock().ok()?.load(Ordering::SeqCst) { return None; }
        self.verified_binding.lock().ok()?.clone()
    }

    pub fn is_loaded(&self) -> bool {
        self.loaded_flag.load(Ordering::SeqCst)
    }

    pub fn is_busy(&self) -> bool {
        self.busy.load(Ordering::SeqCst)
    }

    /// Finish persistence, release the model on its owning thread, then join
    /// both threads before native application termination can finalize C++.
    /// Explicit callers can withhold the clean-session marker on a failed join.
    pub fn shutdown(&mut self) -> Result<(), &'static str> {
        self.shutdown.store(true, Ordering::SeqCst);
        self.user_stop_epoch.fetch_add(1, Ordering::SeqCst);
        self.stop.store(true, Ordering::SeqCst);
        self.cancel.lock().unwrap().store(true, Ordering::SeqCst);

        let _ = self.tx.send(Cmd::Shutdown);
        if let Some(m) = self.monitor.as_ref() {
            m.thread().unpark();
        }
        let mut joined = true;
        if let Some(w) = self.worker.take() {
            joined &= w.join().is_ok();
        }
        if let Some(m) = self.monitor.take() {
            joined &= m.join().is_ok();
        }
        if joined { Ok(()) } else { Err("The local runtime did not stop cleanly.") }
    }
}

impl Drop for EngineRuntime {
    fn drop(&mut self) {
        let _ = self.shutdown();
    }
}

/// Admit file changes while holding the shared runtime lock. Shutdown removes
/// the runtime before joining its worker, so an absent runtime is unavailable,
/// not evidence that native code has stopped using model bytes.
pub fn begin_runtime_file_maintenance(runtime: &Mutex<Option<EngineRuntime>>) -> Result<FileMaintenance, ()> {
    runtime.lock().map_err(|_| ())?.as_ref().ok_or(())?.begin_file_maintenance()
}

/// How long Stop and delete wait for the worker to release a model.
pub const UNLOAD_WAIT: Duration = Duration::from_secs(10);
/// Error code: the worker did not release the model in time.
pub const UNLOAD_TIMEOUT: &str = "unload_timeout";
/// Error code: another model (or its cancelled load) still holds model files.
pub const MODEL_LOADED: &str = "model_loaded";

/// A dropped ack means the worker exited (quit), so nothing is loaded any more.
pub fn wait_unload_ack(done: Receiver<()>, timeout: Duration) -> Result<(), &'static str> {
    match done.recv_timeout(timeout) {
        Ok(()) | Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => Ok(()),
        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => Err(UNLOAD_TIMEOUT),
    }
}

/// Unload and wait. The shared runtime lock is held only to queue the request,
/// never across the wait, so other commands keep working meanwhile.
pub fn unload_runtime_and_wait(runtime: &Mutex<Option<EngineRuntime>>, timeout: Duration) -> Result<(), String> {
    let done = {
        let guard = runtime.lock().map_err(|_| "The local runtime could not be stopped.")?;
        match guard.as_ref() { Some(rt) => rt.begin_unload_wait(), None => return Ok(()) }
    };
    wait_unload_ack(done, timeout).map_err(str::to_string)
}

/// Delete stops first: when the model being deleted is loaded or loading, unload it and wait.
/// Another running model is left alone; only the person's own Stop stops it.
pub fn unload_target_and_wait(runtime: &Mutex<Option<EngineRuntime>>, target: &str, timeout: Duration) -> Result<(), String> {
    let done = {
        let guard = runtime.lock().map_err(|_| "The local runtime could not be stopped.")?;
        match guard.as_ref() { Some(rt) => rt.begin_target_unload_wait(target)?, None => None }
    };
    match done { Some(done) => wait_unload_ack(done, timeout).map_err(str::to_string), None => Ok(()) }
}

/// File maintenance for deleting `target`, stopping that model first when it runs.
pub fn begin_file_maintenance_for_delete(runtime: &Mutex<Option<EngineRuntime>>, target: &str, timeout: Duration) -> Result<FileMaintenance, String> {
    unload_target_and_wait(runtime, target, timeout)?;
    begin_runtime_file_maintenance(runtime).map_err(|_| MODEL_LOADED.to_string())
}

/// The clean marker is the final step, after the runtime was removed from the
/// command path and all native resources and threads have been released.
pub fn shutdown_session(runtime: &Mutex<Option<EngineRuntime>>, store: &Store) -> Result<(), String> {
    let runtime = runtime.lock().map_err(|_| "The local runtime could not be stopped.")?.take();
    if let Some(mut runtime) = runtime {
        runtime.shutdown().map_err(str::to_string)?;
    }
    store.update_session(|s| s.clean_shutdown = true).map(|_| ()).map_err(|e| e.to_string())
}

#[allow(clippy::too_many_arguments)]
fn worker_loop(
    mut engine: Box<dyn Engine>,
    store: Store,
    sink: Arc<dyn EngineSink>,
    rx: Receiver<Cmd>,
    status: Arc<Mutex<EngineStatus>>,
    stop: Arc<AtomicBool>,
    busy: Arc<AtomicBool>,
    loaded_flag: Arc<AtomicBool>,
    pending_load: Arc<Mutex<Option<String>>>,
    outstanding_loads: Arc<AtomicUsize>,
    shutdown: Arc<AtomicBool>,
    verified_binding: Arc<Mutex<Option<(String, String)>>>,
    user_stop_epoch: Arc<AtomicU64>,
) {
    let publish = |engine: &dyn Engine| {
        *status.lock().unwrap() = engine.status();
    };
    while let Ok(cmd) = rx.recv() {
        // A queued request must never restart work after native quit latched.
        if shutdown.load(Ordering::SeqCst) {
            break;
        }
        match cmd {
            Cmd::Shutdown => break,
            Cmd::Unload(ack) => {
                *verified_binding.lock().unwrap() = None;
                engine.unload();
                loaded_flag.store(false, Ordering::SeqCst);
                publish(engine.as_ref());
                sink.emit(EngineEvent::Unloaded);
                if let Some(ack) = ack { let _ = ack.send(()); }
            }
            Cmd::Load(req,cancel) => {
                *verified_binding.lock().unwrap() = None;
                busy.store(true, Ordering::SeqCst);
                loaded_flag.store(false, Ordering::SeqCst);
                {
                    let mut s = status.lock().unwrap();
                    s.state = EngineStateKind::Loading;
                    s.model_id = Some(req.model_id.clone());
                    s.model_name = Some(req.model_name.clone());
                }
                let r = engine.load(&req, sink.clone(), &cancel);
                // Pair completion with load/cancel's pending lock. Otherwise a
                // cancel/restart can invalidate this token after the check but
                // before an old Ready event is published for the same model.
                let mut pending = pending_load.lock().unwrap();
                let r=if cancel.load(Ordering::SeqCst) || shutdown.load(Ordering::SeqCst){Err(EngineError::NotLoaded)}else{r};
                busy.store(false, Ordering::SeqCst);
                // This load is no longer pending (a newer, different one may be).
                if !cancel.load(Ordering::SeqCst) && pending.as_deref() == Some(req.model_id.as_str()) {
                    *pending = None;
                }
                match r {
                    Ok(loaded) => {
                        if let Some(digest) = req.expected_sha256.as_ref().filter(|s| s.len() == 64 && s.bytes().all(|c| c.is_ascii_hexdigit())) {
                            *verified_binding.lock().unwrap() = Some((req.model_id.clone(), digest.to_lowercase()));
                        }
                        loaded_flag.store(true, Ordering::SeqCst);
                        publish(engine.as_ref());
                        sink.emit(EngineEvent::Ready {
                            model_id: req.model_id.clone(),
                            model_name: req.model_name.clone(),
                            device: loaded.device,
                            gpu_layers: loaded.gpu_layers,
                            gpu_expected: loaded.gpu_expected,
                            load_ms: loaded.load_ms,
                        });
                    }
                    Err(EngineError::NotLoaded) => {
                        // Cancelled by the user: W6 `○ No model running`.
                        engine.unload();
                        publish(engine.as_ref());
                        sink.emit(EngineEvent::Unloaded);
                    }
                    Err(_) => {
                        // The engine already emitted NotAvailable / LoadFailed.
                        publish(engine.as_ref());
                    }
                }
                outstanding_loads.fetch_sub(1, Ordering::SeqCst);
                drop(pending);
            }
            Cmd::GenerateApi(api) => {
                if !loaded_flag.load(Ordering::SeqCst)
                    || api.expected_model.as_ref().is_some_and(|id| engine.status().model_id.as_ref() != Some(id))
                    || api.guard.as_ref().is_some_and(|guard| !guard())
                    || api.stop_epoch.is_some_and(|epoch| epoch != user_stop_epoch.load(Ordering::SeqCst)) {
                    let _ = api.done_tx.send(ApiGenerateDone {
                        outcome: Err(EngineError::NotLoaded),
                        text: String::new(),
                    });
                    continue;
                }
                busy.store(true, Ordering::SeqCst);
                let acc = Arc::new(Mutex::new(String::new()));
                let api_sink = Arc::new(ApiStreamSink {
                    acc: acc.clone(),
                    token_tx: api.token_tx.clone(),
                });
                // Cancel only this Team API job if its process/consent/load
                // lease ends. An unrelated Tug chat's Stop token is untouched.
                let own_stop = Arc::new(AtomicBool::new(false));
                let done = Arc::new(AtomicBool::new(false));
                let watcher = api.guard.clone().map(|guard| {
                    let own_stop = own_stop.clone(); let done = done.clone(); let epochs = user_stop_epoch.clone(); let expected_epoch = api.stop_epoch;
                    std::thread::spawn(move || {
                        while !done.load(Ordering::SeqCst) {
                            if expected_epoch.is_some_and(|epoch| epoch != epochs.load(Ordering::SeqCst)) || !guard() { own_stop.store(true, Ordering::SeqCst); break; }
                            std::thread::sleep(Duration::from_millis(25));
                        }
                    })
                });
                // The same owner-first guard covers local API, Team and MCP turns on this computer.
                let user_epoch = user_stop_epoch.load(Ordering::SeqCst);
                let watch = crate::device_guard::watch(crate::device_guard::Role::Owner, if api.guard.is_some() { own_stop.clone() } else { stop.clone() });
                let r = engine.generate(&api.req, api_sink, if api.guard.is_some() { &own_stop } else { &stop });
                let guard_stopped = watch.and_then(|w| w.finish()).is_some();
                if guard_stopped && api.guard.is_none() && user_stop_epoch.load(Ordering::SeqCst) == user_epoch { stop.store(false, Ordering::SeqCst); }
                done.store(true, Ordering::SeqCst);
                if let Some(watcher) = watcher { let _ = watcher.join(); }
                let r = if api.guard.as_ref().is_some_and(|guard| !guard() || own_stop.load(Ordering::SeqCst) || matches!(&r, Ok(GenerateOutcome::Stopped { .. }))) { Err(EngineError::NotLoaded) } else { r };
                busy.store(false, Ordering::SeqCst);
                let text = acc.lock().unwrap().clone();
                let outcome = match r {
                    Ok(o) => {
                        // Stopping a managed sidecar can also unload its model.
                        // Do not leave the UI or the API advertising it as ready.
                        let still_loaded = engine.status().state == EngineStateKind::Ready;
                        loaded_flag.store(still_loaded, Ordering::SeqCst);
                        publish(engine.as_ref());
                        if !still_loaded {
                            sink.emit(EngineEvent::Unloaded);
                        }
                        Ok(o)
                    }
                    Err(e) => {
                        if let EngineError::Crashed { reason, oom } = &e {
                            engine.unload();
                            loaded_flag.store(false, Ordering::SeqCst);
                            publish(engine.as_ref());
                            sink.emit(EngineEvent::Crashed {
                                model_id: status.lock().unwrap().model_id.clone().unwrap_or_default(),
                                reason: reason.clone(),
                                oom: *oom,
                            });
                        }
                        Err(e)
                    }
                };
                let _ = api.done_tx.send(ApiGenerateDone { outcome, text });
            }
            Cmd::Generate(req, _reply) => {
                if !loaded_flag.load(Ordering::SeqCst) {
                    sink.emit(EngineEvent::Crashed {
                        model_id: status.lock().unwrap().model_id.clone().unwrap_or_default(),
                        reason: EngineError::NotLoaded.to_string(),
                        oom: false,
                    });
                    continue;
                }
                busy.store(true, Ordering::SeqCst);
                let acc = Arc::new(Accumulating {
                    inner: sink.clone(),
                    text: Mutex::new(String::new()),
                    message_id: req.message_id.clone(),
                });
                // Recheck on the engine thread after all queued loads: a model
                // switch cannot send a file-backed chat to paired computers.
                let file_backed = store.get_chat(&req.chat_id).ok().flatten()
                    .is_some_and(|c| c.local_only || c.messages.iter().any(|m| !m.citations.is_empty()));
                // Owner-first device guard: the person's own chat keeps going while they type and
                // stops only when the computer is about to struggle (memory, swap, critical heat).
                // Split models still allocate memory on this computer, so watch the owner too.
                let user_epoch = user_stop_epoch.load(Ordering::SeqCst);
                let watch = crate::device_guard::watch(crate::device_guard::Role::Owner, stop.clone());
                let generate_started = std::time::Instant::now();
                let mut r = if (req.local_only || file_backed) && !engine.is_local() {
                    Err(EngineError::Crashed { reason: "Use a model running on this computer for chats with files.".into(), oom: false })
                } else { engine.generate(&req, acc.clone(), &stop) };
                // File provenance is host metadata, read once for the retry and the footer.
                let citations = if matches!(r, Ok(GenerateOutcome::Complete { .. } | GenerateOutcome::LengthLimited { .. })) {
                    store.get_chat(&req.chat_id).ok().flatten()
                        .and_then(|c| c.messages.into_iter().find(|m| m.id == req.message_id))
                        .map(|m| m.citations).unwrap_or_default()
                } else { vec![] };
                // A file reply with no answer (a small model copying the format) is asked once more, quietly
                // and capped, still busy and under the device guard. Stop during it is a normal stopped reply.
                let mut retried: Option<String> = None;
                let first = acc.text.lock().unwrap().clone();
                if let Some(retry) = crate::file_chat::retry_request(&first, &citations, &req) {
                    let quiet = Arc::new(Accumulating { inner: Arc::new(|_: EngineEvent| {}), text: Mutex::new(String::new()), message_id: retry.message_id.clone() });
                    match engine.generate(&retry, quiet.clone(), &stop) {
                        Ok(GenerateOutcome::Complete { .. } | GenerateOutcome::LengthLimited { .. }) if !stop.load(Ordering::SeqCst) => {
                            retried = Some(quiet.text.lock().unwrap().clone());
                        }
                        Ok(_) => r = Ok(GenerateOutcome::Stopped { tokens: 0 }),
                        Err(e) => r = Err(e),
                    }
                }
                let generate_ms = generate_started.elapsed().as_millis() as u64;
                let guard_reason = watch.and_then(|w| w.finish()).map(|d| crate::device_guard::stopped_line(&d));
                // `stop` is shared with queued work: a guard stop must not stop the next request too.
                // The guard checks that request again within a second if the computer is still struggling.
                if guard_reason.is_some() && user_stop_epoch.load(Ordering::SeqCst) == user_epoch { stop.store(false, Ordering::SeqCst); }
                busy.store(false, Ordering::SeqCst);
                let text = acc.text.lock().unwrap().clone();
                let length_limited = matches!(&r, Ok(GenerateOutcome::LengthLimited { .. }));
                match r {
                    Ok(GenerateOutcome::Complete {
                        tokens,
                        first_token_ms,
                        history_complete,
                        context_fill_pct,
                    } | GenerateOutcome::LengthLimited { tokens, first_token_ms, history_complete, context_fill_pct }) => {
                        // An omitted citation gets an explicitly labelled footer, never fake tokens.
                        let final_text = crate::file_chat::final_reply(&text, &citations, &req, retried.as_deref());
                        let text = final_text.as_deref().unwrap_or(&text);
                        // PERSIST BEFORE COMPLETE.
                        let persisted =
                            persist_answer(&store, &req.chat_id, &req.message_id, &text, !length_limited, length_limited, length_limited);
                        sink.emit(EngineEvent::Complete {
                            final_text,
                            length_limited,
                            chat_id: req.chat_id.clone(),
                            message_id: req.message_id.clone(),
                            persisted,
                            tokens,
                            first_token_ms,
                            // The host may have left older turns out before the engine saw the request.
                            history_complete: !crate::commands::chat_context::take_trimmed(&req.message_id) && history_complete,
                            context_fill_pct,
                            tokens_per_sec: super::prefix_reuse::enabled()
                                .then(|| measured_tokens_per_sec(tokens, first_token_ms, generate_ms))
                                .flatten(),
                        });
                    }
                    Ok(GenerateOutcome::Stopped { .. }) => {
                        // A managed sidecar may cancel by terminating its process.
                        // Keep the host's loaded/status projection honest in that case.
                        let still_loaded = engine.status().state == EngineStateKind::Ready;
                        loaded_flag.store(still_loaded, Ordering::SeqCst);
                        publish(engine.as_ref());
                        let persisted =
                            persist_answer(&store, &req.chat_id, &req.message_id, &text, false, true, false);
                        sink.emit(EngineEvent::Stopped {
                            chat_id: req.chat_id.clone(),
                            message_id: req.message_id.clone(),
                            persisted,
                            guard_reason,
                        });
                        if !still_loaded {
                            sink.emit(EngineEvent::Unloaded);
                        }
                    }
                    Err(e) => {
                        // Keep whatever was written (L-W3-12: nothing you wrote is lost).
                        let _ = persist_answer(&store, &req.chat_id, &req.message_id, &text, false, true, false);
                        let (reason, oom) = match e {
                            EngineError::Crashed { reason, oom } => (reason, oom),
                            other => (other.to_string(), false),
                        };
                        engine.unload();
                        loaded_flag.store(false, Ordering::SeqCst);
                        publish(engine.as_ref());
                        sink.emit(EngineEvent::Crashed {
                            model_id: status.lock().unwrap().model_id.clone().unwrap_or_default(),
                            reason,
                            oom,
                        });
                    }
                }
            }
        }
    }
    // Explicitly release contexts, subprocesses and model/backend leases on
    // the same thread that used them, before its JoinHandle completes.
    engine.unload();
    loaded_flag.store(false, Ordering::SeqCst);
    busy.store(false, Ordering::SeqCst);
    *pending_load.lock().unwrap() = None;
    publish(engine.as_ref());
    drop(engine);
}

/// A sink wrapper that forwards every event and accumulates the answer text
/// for the message being generated.
struct Accumulating {
    inner: Arc<dyn EngineSink>,
    text: Mutex<String>,
    message_id: String,
}

/// Forwards tokens to the loopback API client without touching chat storage.
struct ApiStreamSink {
    acc: Arc<Mutex<String>>,
    token_tx: Option<std::sync::mpsc::Sender<String>>,
}

impl EngineSink for ApiStreamSink {
    fn emit(&self, event: EngineEvent) {
        if let EngineEvent::Token { text, .. } = event {
            self.acc.lock().unwrap().push_str(&text);
            if let Some(tx) = &self.token_tx {
                let _ = tx.send(text);
            }
        }
    }
}

impl EngineSink for Accumulating {
    fn emit(&self, event: EngineEvent) {
        if let EngineEvent::Token { message_id, text, .. } = &event {
            if *message_id == self.message_id {
                self.text.lock().unwrap().push_str(text);
            }
        }
        self.inner.emit(event);
    }
}

/// Write the assistant message into its chat and flush to disk. Returns true
/// only when the write succeeded — the value the Complete event carries.
fn persist_answer(
    store: &Store,
    chat_id: &str,
    message_id: &str,
    text: &str,
    complete: bool,
    stopped: bool,
    length_limited: bool,
) -> bool {
    let Ok(Some(mut chat)) = store.get_chat(chat_id) else {
        return false;
    };
    apply_answer(&mut chat, message_id, text, complete, stopped);
    if let Some(m) = chat.messages.iter_mut().find(|m| m.id == message_id) { m.length_limited = length_limited; }
    store.flush_chat(&chat).is_ok()
}

pub fn apply_answer(chat: &mut Chat, message_id: &str, text: &str, complete: bool, stopped: bool) {
    if let Some(m) = chat.messages.iter_mut().find(|m| m.id == message_id) {
        m.text = text.to_string();
        m.complete = complete;
        m.stopped = stopped;
    } else {
        chat.messages.push(ChatMessage { model_id: Some(chat.model_id.clone()), model_name: Some(chat.model_name.clone()), citations: vec![],
            id: message_id.to_string(),
            role: "assistant".into(),
            text: text.to_string(),
            complete,
            stopped,
            length_limited: false,
        });
    }
    chat.generating = false;
}

/// One reclaimable-memory read for the pressure monitor and Mac sharing.
pub(crate) fn available_memory_bytes(sys: &sysinfo::System) -> u64 {
    #[cfg(target_os = "macos")]
    { macos_memory::available_memory().unwrap_or_else(|| sys.available_memory()).min(sys.total_memory()) }
    #[cfg(not(target_os = "macos"))]
    { sys.available_memory().min(sys.total_memory()) }
}

fn monitor_loop(sink: Arc<dyn EngineSink>, loaded: Arc<AtomicBool>, shutdown: Arc<AtomicBool>) {
    let mut sys = sysinfo::System::new();
    let mut active = false;
    while !shutdown.load(Ordering::SeqCst) {
        std::thread::park_timeout(Duration::from_millis(3000));
        if shutdown.load(Ordering::SeqCst) { break; }
        if !loaded.load(Ordering::SeqCst) {
            if active {
                active = false;
                sink.emit(EngineEvent::MemoryPressure {
                    active: false,
                    available_bytes: 0,
                    total_bytes: 0,
                });
            }
            continue;
        }
        sys.refresh_memory();
        let total = sys.total_memory();
        let avail = available_memory_bytes(&sys);
        #[cfg(target_os = "macos")]
        let (level, reported_avail) = (
            macos_memory::pressure_level(),
            avail,
        );
        #[cfg(not(target_os = "macos"))]
        let (level, reported_avail) = (None, avail);
        if let Some(next) = pressure_level_transition(active, level, avail, total) {
            active = next;
            sink.emit(EngineEvent::MemoryPressure {
                active,
                available_bytes: reported_avail,
                total_bytes: total,
            });
        }
    }
}

/// Kernel pressure enters at warn/critical and clears only at normal. Repeated
/// warning/critical samples do not emit again; the monitor keeps its 3s cadence.
/// A missing/unrecognized level retains the sysinfo ratio's hysteresis.
fn pressure_level_transition(
    active: bool,
    level: Option<u32>,
    available: u64,
    total: u64,
) -> Option<bool> {
    match level {
        Some(1) => active.then_some(false),
        Some(2 | 4) => (!active).then_some(true),
        _ => pressure_transition(active, available, total),
    }
}

#[cfg(target_os = "macos")]
pub(crate) fn macos_available_memory() -> Option<u64> {
    macos_memory::available_memory()
}

#[cfg(target_os = "macos")]
mod macos_memory {
    use std::mem::{offset_of, size_of};

    pub(super) fn pressure_level() -> Option<u32> {
        let mut level = 0u32;
        let mut len = size_of::<u32>();
        // SAFETY: the name is NUL-terminated, the output points to a writable
        // u32 of the advertised size, and null newp makes this a read-only query.
        let result = unsafe {
            libc::sysctlbyname(
                b"kern.memorystatus_vm_pressure_level\0".as_ptr().cast(),
                (&mut level as *mut u32).cast(),
                &mut len,
                std::ptr::null_mut(),
                0,
            )
        };
        (result == 0 && len == size_of::<u32>() && matches!(level, 1 | 2 | 4)).then_some(level)
    }

    pub(super) fn available_memory() -> Option<u64> {
        // libc exposes the statistics reader but not the send-right release.
        extern "C" {
            fn mach_port_deallocate(
                task: libc::mach_port_t,
                name: libc::mach_port_t,
            ) -> libc::kern_return_t;
        }
        // SAFETY: vm_statistics64 contains only integer fields; the zeroed
        // buffer and count match HOST_VM_INFO64's ABI. The host send right is
        // released after the query, including on failure.
        let (stat, count, result, page_size) = unsafe {
            let mut stat = std::mem::zeroed::<libc::vm_statistics64>();
            let mut count = libc::HOST_VM_INFO64_COUNT;
            #[allow(deprecated)]
            let host = libc::mach_host_self();
            let result = libc::host_statistics64(
                host,
                libc::HOST_VM_INFO64,
                (&mut stat as *mut libc::vm_statistics64).cast(),
                &mut count,
            );
            #[allow(deprecated)]
            mach_port_deallocate(libc::mach_task_self(), host);
            (stat, count, result, libc::sysconf(libc::_SC_PAGESIZE))
        };
        // Kernels may return an older, shorter revision than libc's struct.
        // Only the prefix through speculative_count is needed here.
        let required_bytes = offset_of!(libc::vm_statistics64, speculative_count) + size_of::<u32>();
        if result != libc::KERN_SUCCESS
            || (count as usize) * size_of::<libc::integer_t>() < required_bytes
            || page_size <= 0
        {
            return None;
        }
        // Apple's free_count already includes speculative pages, so this is
        // free + speculative + inactive + purgeable without counting them twice.
        let pages = u64::from(stat.free_count)
            + u64::from(stat.inactive_count)
            + u64::from(stat.purgeable_count);
        Some(pages * page_size as u64)
    }
}

/// Hysteresis: returns Some(new_state) only on a transition.
pub fn pressure_transition(active: bool, available: u64, total: u64) -> Option<bool> {
    if total == 0 {
        return None;
    }
    let frac = available as f64 / total as f64;
    if !active && frac < PRESSURE_ENTER {
        Some(true)
    } else if active && frac > PRESSURE_CLEAR {
        Some(false)
    } else {
        None
    }
}

/// Tokens per second of the answer itself: the first token ends the wait, the rest is the speed.
/// None when fewer than two tokens came out or the timing is not usable.
pub(crate) fn measured_tokens_per_sec(tokens: u32, first_token_ms: Option<u64>, total_ms: u64) -> Option<f64> {
    let first = first_token_ms?;
    if tokens < 2 || total_ms <= first { return None; }
    let v = (tokens - 1) as f64 / ((total_ms - first) as f64 / 1000.0);
    (v.is_finite() && v > 0.0).then(|| (v * 10.0).round() / 10.0)
}

#[cfg(test)]
mod tests {

    #[test]
    fn flag_off_complete_event_json_is_unchanged() {
        let ev = |tokens_per_sec| serde_json::to_value(EngineEvent::Complete {
            final_text: None, length_limited: false, chat_id: "c".into(), message_id: "m".into(), persisted: true,
            tokens: 3, first_token_ms: Some(5), history_complete: true, context_fill_pct: None, tokens_per_sec,
        }).unwrap();
        assert!(ev(None).get("tokensPerSec").is_none(), "flag off adds no field");
        assert_eq!(ev(Some(7.5))["tokensPerSec"], 7.5);
    }

    #[test]
    fn measured_speed_counts_only_the_tokens_after_the_first() {
        assert_eq!(measured_tokens_per_sec(11, Some(2000), 4000), Some(5.0));
        assert_eq!(measured_tokens_per_sec(1, Some(2000), 4000), None);
        assert_eq!(measured_tokens_per_sec(20, None, 4000), None);
        assert_eq!(measured_tokens_per_sec(20, Some(4000), 4000), None);
    }
    use super::*;
    use crate::store::{new_id, now_iso};

    /// A scripted engine: loads instantly, streams the given pieces.
    struct Scripted {
        pieces: Vec<&'static str>,
        loaded: bool,
        fail_at: Option<usize>,
    }

    impl Engine for Scripted {
        fn name(&self) -> &'static str {
            "scripted"
        }
        fn load(
            &mut self,
            req: &LoadRequest,
            sink: Arc<dyn EngineSink>,
            _cancel: &AtomicBool,
        ) -> Result<Loaded, EngineError> {
            sink.emit(EngineEvent::LoadPhase {
                model_id: req.model_id.clone(),
                phase: LoadPhase::LoadingFile,
            });
            self.loaded = true;
            Ok(Loaded {
                device: Device::Cpu,
                gpu_layers: 0,
                gpu_expected: false,
                load_ms: 1,
            })
        }
        fn generate(
            &mut self,
            req: &GenerateRequest,
            sink: Arc<dyn EngineSink>,
            stop: &AtomicBool,
        ) -> Result<GenerateOutcome, EngineError> {
            let mut n = 0;
            for (i, p) in self.pieces.iter().enumerate() {
                if Some(i) == self.fail_at {
                    return Err(EngineError::Crashed {
                        reason: "ggml_metal: failed to allocate buffer".into(),
                        oom: true,
                    });
                }
                if stop.load(Ordering::SeqCst) {
                    return Ok(GenerateOutcome::Stopped { tokens: n });
                }
                sink.emit(EngineEvent::Token {
                    chat_id: req.chat_id.clone(),
                    message_id: req.message_id.clone(),
                    text: p.to_string(),
                });
                n += 1;
            }
            Ok(GenerateOutcome::Complete {
                tokens: n,
                first_token_ms: Some(5),
                history_complete: true,
                context_fill_pct: None,
            })
        }
        fn unload(&mut self) {
            self.loaded = false;
        }
        fn status(&self) -> EngineStatus {
            let mut s = EngineStatus::idle("scripted");
            if self.loaded {
                s.state = EngineStateKind::Ready;
            }
            s
        }
    }

    /// A sink that, on Complete/Stopped, reads the chat file to prove the
    /// answer was already on disk when the event arrived.
    struct DiskChecking {
        store: Store,
        chat_id: String,
        seen_on_disk_at_complete: Mutex<Option<String>>,
        events: Mutex<Vec<EngineEvent>>,
    }

    impl EngineSink for DiskChecking {
        fn emit(&self, event: EngineEvent) {
            if matches!(event, EngineEvent::Complete { .. } | EngineEvent::Stopped { .. }) {
                let chat = self.store.get_chat(&self.chat_id).unwrap().unwrap();
                let a = chat.messages.iter().find(|m| m.role == "assistant").unwrap();
                *self.seen_on_disk_at_complete.lock().unwrap() = Some(a.text.clone());
            }
            self.events.lock().unwrap().push(event);
        }
    }

    #[test]
    fn safety_length_cutoff_is_saved_as_incomplete_with_its_reason() {
        let dir = tempfile::tempdir().unwrap(); let store = Store::new(dir.path());
        let (chat, message) = seed_chat(&store);
        assert!(persist_answer(&store, &chat, &message, "partial sentence", false, true, true));
        let reloaded = Store::new(dir.path()).get_chat(&chat).unwrap().unwrap();
        let answer = reloaded.messages.iter().find(|m| m.id == message).unwrap();
        assert!(!answer.complete); assert!(answer.stopped); assert!(answer.length_limited);
    }
    fn seed_chat(store: &Store) -> (String, String) {
        let chat_id = new_id();
        let msg_id = new_id();
        let chat = Chat { tug: false, local_only: false,
            id: chat_id.clone(),
            model_id: "m".into(),
            model_name: "M".into(),
            messages: vec![
                ChatMessage { model_id: None, model_name: None, citations: vec![],
                    id: new_id(),
                    role: "user".into(),
                    text: "hi".into(),
                    complete: true,
                    length_limited: false, stopped: false,
                },
                ChatMessage { model_id: None, model_name: None, citations: vec![],
                    id: msg_id.clone(),
                    role: "assistant".into(),
                    text: String::new(),
                    complete: false,
                    length_limited: false, stopped: false,
                },
            ],
            created_at: now_iso(),
            updated_at: now_iso(),
            generating: true,
            system_prompt: None,
            title: None,
        };
        store.flush_chat(&chat).unwrap();
        (chat_id, msg_id)
    }

    fn wait_for<F: Fn() -> bool>(f: F) {
        for _ in 0..200 {
            if f() {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("timed out");
    }

    /// A bounded fixture: first completion waits for cancellation, later ones
    /// finish normally. Never run real inference to check lifecycle controls.
    struct ApiUntilStopped {
        inner: Scripted,
        first: bool,
        unload_on_stop: bool,
    }
    impl Engine for ApiUntilStopped {
        fn name(&self) -> &'static str { self.inner.name() }
        fn load(&mut self, req: &LoadRequest, sink: Arc<dyn EngineSink>, cancel: &AtomicBool) -> Result<Loaded, EngineError> {
            self.inner.load(req, sink, cancel)
        }
        fn generate(&mut self, req: &GenerateRequest, sink: Arc<dyn EngineSink>, stop: &AtomicBool) -> Result<GenerateOutcome, EngineError> {
            if !self.first { return self.inner.generate(req, sink, stop); }
            self.first = false;
            sink.emit(EngineEvent::Token {
                chat_id: req.chat_id.clone(), message_id: req.message_id.clone(), text: "partial".into(),
            });
            let deadline = std::time::Instant::now() + Duration::from_secs(2);
            while !stop.load(Ordering::SeqCst) && std::time::Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(1));
            }
            if !stop.load(Ordering::SeqCst) {
                return Err(EngineError::Crashed { reason: "fixture cancellation timed out".into(), oom: false });
            }
            if self.unload_on_stop { self.inner.unload(); }
            Ok(GenerateOutcome::Stopped { tokens: 1 })
        }
        fn unload(&mut self) { self.inner.unload(); }
        fn status(&self) -> EngineStatus { self.inner.status() }
    }

    fn api_cancellation_fixture(unload_on_stop: bool) -> (tempfile::TempDir, EngineRuntime, Arc<RecordingSink>) {
        let dir = tempfile::tempdir().unwrap();
        let sink = Arc::new(RecordingSink::default());
        let engine = ApiUntilStopped {
            inner: Scripted { pieces: vec!["next"], loaded: false, fail_at: None },
            first: true,
            unload_on_stop,
        };
        let rt = EngineRuntime::start(Box::new(engine), Store::new(dir.path()), sink.clone());
        rt.load(LoadRequest { model_id: "m".into(), model_name: "M".into(), path: "/fixture".into(), expected_sha256: None, });
        wait_for(|| rt.is_loaded());
        (dir, rt, sink)
    }

    struct PortableTeamApiEngine { inner: ApiUntilStopped, id: Option<String>, gate: Option<(Sender<()>, Receiver<()>)>, release_completes: bool }
    impl Engine for PortableTeamApiEngine {
        fn name(&self) -> &'static str { "portable-team-api-fixture" }
        fn load(&mut self, req: &LoadRequest, sink: Arc<dyn EngineSink>, cancel: &AtomicBool) -> Result<Loaded, EngineError> {
            self.id = Some(req.model_id.clone()); self.inner.load(req, sink, cancel)
        }
        fn generate(&mut self, req: &GenerateRequest, sink: Arc<dyn EngineSink>, stop: &AtomicBool) -> Result<GenerateOutcome, EngineError> {
            if self.inner.first { if let Some((entered, release)) = &self.gate { entered.send(()).unwrap(); release.recv_timeout(Duration::from_secs(3)).unwrap(); if self.release_completes { self.inner.first = false; } } }
            self.inner.generate(req, sink, stop)
        }
        fn unload(&mut self) { self.inner.unload(); self.id = None; }
        fn status(&self) -> EngineStatus { let mut status = self.inner.status(); status.model_id = self.id.clone(); status }
    }
    fn portable_team_api_fixture() -> (tempfile::TempDir, EngineRuntime) {
        let dir = tempfile::tempdir().unwrap();
        let rt = EngineRuntime::start(Box::new(PortableTeamApiEngine {
            inner: ApiUntilStopped { inner: Scripted { pieces: vec!["next"], loaded: false, fail_at: None }, first: true, unload_on_stop: false }, id: None, gate: None, release_completes: false,
        }), Store::new(dir.path()), Arc::new(RecordingSink::default()));
        rt.load(LoadRequest { model_id: "m".into(), model_name: "M".into(), path: "/fixture".into(), expected_sha256: Some("a".repeat(64)) });
        wait_for(|| rt.verified_binding().is_some());
        (dir, rt)
    }
    #[test]
    fn prewarm_never_replaces_ready_or_generating_weights() {
        let (_dir, rt) = portable_team_api_fixture();
        let request = || LoadRequest { model_id: "other".into(), model_name: "Other".into(), path: "/fixture".into(), expected_sha256: Some("b".repeat(64)) };
        let binding = rt.verified_binding();
        assert!(rt.prewarm_owned(request()).is_none());
        assert_eq!(rt.verified_binding(), binding);
        let (tokens, done) = rt.begin_generate_api_guarded(vec![], 8, "m".into(), "a".repeat(64), Arc::new(|| true)).unwrap();
        wait_for(|| rt.is_busy());
        assert!(rt.prewarm_owned(request()).is_none());
        rt.stop();
        let _ = EngineRuntime::wait_generate_api(tokens, done, None);
    }

    #[test]
    fn prewarm_accepts_idle_weights_once_and_respects_file_maintenance() {
        let dir = tempfile::tempdir().unwrap();
        let rt = EngineRuntime::start(Box::new(Scripted { pieces: vec![], loaded: false, fail_at: None }),
            Store::new(dir.path()), Arc::new(RecordingSink::default()));
        let request = || LoadRequest { model_id: "m".into(), model_name: "M".into(), path: "/fixture".into(), expected_sha256: Some("a".repeat(64)) };
        let maintenance = rt.begin_file_maintenance().unwrap();
        assert!(rt.prewarm_owned(request()).is_none());
        drop(maintenance);
        assert!(rt.prewarm_owned(request()).is_some());
        assert!(rt.prewarm_owned(request()).is_none());
        wait_for(|| rt.is_loaded());
        assert!(rt.prewarm_owned(request()).is_none());
    }

    #[test]
    fn portable_team_api_stream_preserves_guard_and_chunks() {
        let (_dir, rt) = portable_team_api_fixture();
        let (tokens, done) = rt.begin_generate_api_guarded_stream(vec![], 8, "m".into(), "a".repeat(64), Arc::new(|| true), true).unwrap();
        assert_eq!(tokens.as_ref().unwrap().recv_timeout(Duration::from_secs(2)).unwrap(), "partial");
        rt.stop();
        assert!(EngineRuntime::wait_generate_api(tokens, done, None).is_err());
        let (tokens, done) = rt.begin_generate_api_guarded_stream(vec![], 8, "m".into(), "a".repeat(64), Arc::new(|| true), true).unwrap();
        assert_eq!(tokens.as_ref().unwrap().recv_timeout(Duration::from_secs(2)).unwrap(), "next");
        assert_eq!(EngineRuntime::wait_generate_api(tokens, done, None).unwrap().1, "next");
    }
    #[test]
    fn portable_team_api_revocation_stops_only_its_own_job() {
        let (_dir, rt) = portable_team_api_fixture();
        let allowed = Arc::new(AtomicBool::new(true));
        let guard: ApiGuard = { let allowed = allowed.clone(); Arc::new(move || allowed.load(Ordering::SeqCst)) };
        let (tokens, done) = rt.begin_generate_api_guarded(vec![], 8, "m".into(), "a".repeat(64), guard).unwrap();
        wait_for(|| rt.is_busy()); allowed.store(false, Ordering::SeqCst);
        assert!(EngineRuntime::wait_generate_api(tokens, done, None).is_err());
        let (tokens, done) = rt.begin_generate_api(vec![], 8, false).unwrap();
        let (outcome, text) = EngineRuntime::wait_generate_api(tokens, done, None).unwrap();
        assert!(matches!(outcome, GenerateOutcome::Complete { .. }));
        assert_eq!(text, "next");
        assert!(rt.is_loaded());
    }
    #[test]
    fn portable_team_api_user_stop_never_promotes_partial_text() {
        let (_dir, rt) = portable_team_api_fixture();
        let (tokens, done) = rt.begin_generate_api_guarded(vec![], 8, "m".into(), "a".repeat(64), Arc::new(|| true)).unwrap();
        wait_for(|| rt.is_busy()); rt.stop();
        assert!(EngineRuntime::wait_generate_api(tokens, done, None).is_err());
        assert!(rt.is_loaded());
    }
    #[test]
    fn portable_team_api_enqueue_preserves_unrelated_stop_and_ignores_stale_stop_for_new_work() {
        let dir = tempfile::tempdir().unwrap();
        let (entered_tx, entered_rx) = channel(); let (release_tx, release_rx) = channel();
        let rt = EngineRuntime::start(Box::new(PortableTeamApiEngine {
            inner: ApiUntilStopped { inner: Scripted { pieces: vec!["next"], loaded: false, fail_at: None }, first: true, unload_on_stop: false },
            id: None, gate: Some((entered_tx, release_rx)), release_completes: false,
        }), Store::new(dir.path()), Arc::new(RecordingSink::default()));
        rt.load(LoadRequest { model_id: "m".into(), model_name: "M".into(), path: "/fixture".into(), expected_sha256: Some("a".repeat(64)) });
        wait_for(|| rt.verified_binding().is_some());
        let (first_tokens, first_done) = rt.begin_generate_api(vec![], 8, false).unwrap();
        entered_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        rt.stop();
        let (tokens, done) = rt.begin_generate_api_guarded(vec![], 8, "m".into(), "a".repeat(64), Arc::new(|| true)).unwrap();
        release_tx.send(()).unwrap();
        let (first, _) = EngineRuntime::wait_generate_api(first_tokens, first_done, None).unwrap();
        assert!(matches!(first, GenerateOutcome::Stopped { .. }));
        let (second, text) = EngineRuntime::wait_generate_api(tokens, done, None).unwrap();
        assert!(matches!(second, GenerateOutcome::Complete { .. })); assert_eq!(text, "next");
    }
    #[test]
    fn portable_team_api_queued_old_load_cannot_use_replacement_weights() {
        let dir = tempfile::tempdir().unwrap();
        let (entered_tx, entered_rx) = channel(); let (release_tx, release_rx) = channel();
        let rt = EngineRuntime::start(Box::new(PortableTeamApiEngine {
            inner: ApiUntilStopped { inner: Scripted { pieces: vec!["next"], loaded: false, fail_at: None }, first: true, unload_on_stop: false },
            id: None, gate: Some((entered_tx, release_rx)), release_completes: true,
        }), Store::new(dir.path()), Arc::new(RecordingSink::default()));
        rt.load(LoadRequest { model_id: "m".into(), model_name: "M".into(), path: "/fixture".into(), expected_sha256: Some("a".repeat(64)) });
        wait_for(|| rt.verified_binding().is_some());
        let (first_tokens, first_done) = rt.begin_generate_api(vec![], 8, false).unwrap();
        entered_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        let (tokens, done) = rt.begin_generate_api_guarded(vec![], 8, "m".into(), "a".repeat(64), Arc::new(|| true)).unwrap();
        rt.load(LoadRequest { model_id: "m".into(), model_name: "Replacement".into(), path: "/fixture-new".into(), expected_sha256: Some("b".repeat(64)) });
        release_tx.send(()).unwrap();
        let _ = EngineRuntime::wait_generate_api(first_tokens, first_done, None);
        assert!(EngineRuntime::wait_generate_api(tokens, done, None).is_err());
        wait_for(|| rt.verified_binding().as_ref().is_some_and(|(_, digest)| digest == &"b".repeat(64)));
        assert!(rt.begin_generate_api_guarded(vec![], 8, "m".into(), "a".repeat(64), Arc::new(|| true)).is_err());
    }

    #[test]
    fn api_stop_keeps_partial_without_saving_a_chat_and_accepts_the_next_request() {
        let (dir, rt, _) = api_cancellation_fixture(false);
        let (tokens, done) = rt.begin_generate_api(vec![], 8, true).unwrap();
        assert_eq!(tokens.as_ref().unwrap().recv_timeout(Duration::from_secs(1)).unwrap(), "partial");
        rt.stop();
        let result = done.recv_timeout(Duration::from_secs(1)).unwrap();
        assert!(matches!(result.outcome, Ok(GenerateOutcome::Stopped { tokens: 1 })));
        assert_eq!(result.text, "partial");
        assert!(rt.is_loaded());
        assert_eq!(rt.status().state, EngineStateKind::Ready);
        let (outcome, text) = rt.generate_api(vec![], 8, None).unwrap();
        assert!(matches!(outcome, GenerateOutcome::Complete { .. }));
        assert_eq!(text, "next");
        assert!(Store::new(dir.path()).load_chats().unwrap().chats.is_empty());
    }

    #[test]
    fn api_unload_and_exit_cancel_the_running_completion() {
        for exit in [false, true] {
            let (_dir, rt, _) = api_cancellation_fixture(false);
            let (tokens, done) = rt.begin_generate_api(vec![], 8, true).unwrap();
            assert_eq!(tokens.as_ref().unwrap().recv_timeout(Duration::from_secs(1)).unwrap(), "partial");
            let cleanup = if exit {
                // Drop also joins the memory monitor, so observe cancellation
                // independently rather than timing the monitor's sleep.
                std::thread::spawn(move || drop(rt))
            } else {
                rt.unload();
                wait_for(|| !rt.is_loaded());
                assert_eq!(rt.status().state, EngineStateKind::Idle);
                std::thread::spawn(move || drop(rt))
            };
            let result = done.recv_timeout(Duration::from_secs(1)).unwrap();
            assert!(matches!(result.outcome, Ok(GenerateOutcome::Stopped { tokens: 1 })));
            assert_eq!(result.text, "partial");
            cleanup.join().unwrap();
        }
    }

    #[test]
    fn api_stopped_sidecar_clears_the_loaded_projection() {
        let (_dir, rt, sink) = api_cancellation_fixture(true);
        let (tokens, done) = rt.begin_generate_api(vec![], 8, true).unwrap();
        assert_eq!(tokens.as_ref().unwrap().recv_timeout(Duration::from_secs(1)).unwrap(), "partial");
        rt.stop();
        let result = done.recv_timeout(Duration::from_secs(1)).unwrap();
        assert!(matches!(result.outcome, Ok(GenerateOutcome::Stopped { .. })));
        assert!(!rt.is_loaded());
        assert_eq!(rt.status().state, EngineStateKind::Idle);
        assert!(sink.snapshot().iter().any(|e| matches!(e, EngineEvent::Unloaded)));
        assert!(matches!(rt.begin_generate_api(vec![], 8, false), Err(EngineError::NotLoaded)));
    }

    #[test]
    fn local_reply_holds_quit_guard_until_complete_stop_or_failure() {
        if crate::work_guard::run_isolated("engine::runtime::tests::local_reply_holds_quit_guard_until_complete_stop_or_failure") { return; }
        struct Gated {
            inner: Scripted,
            release: Arc<AtomicBool>,
            fail: bool,
        }
        impl Engine for Gated {
            fn name(&self) -> &'static str { self.inner.name() }
            fn load(&mut self, req: &LoadRequest, sink: Arc<dyn EngineSink>, cancel: &AtomicBool) -> Result<Loaded, EngineError> { self.inner.load(req, sink, cancel) }
            fn generate(&mut self, req: &GenerateRequest, sink: Arc<dyn EngineSink>, stop: &AtomicBool) -> Result<GenerateOutcome, EngineError> {
                sink.emit(EngineEvent::Token { chat_id: req.chat_id.clone(), message_id: req.message_id.clone(), text: "partial".into() });
                while !self.release.load(Ordering::SeqCst) && !stop.load(Ordering::SeqCst) { std::thread::sleep(Duration::from_millis(1)); }
                if self.fail { return Err(EngineError::NotLoaded); }
                if stop.load(Ordering::SeqCst) { return Ok(GenerateOutcome::Stopped { tokens: 1 }); }
                Ok(GenerateOutcome::Complete { tokens: 1, first_token_ms: None, history_complete: true, context_fill_pct: None })
            }
            fn unload(&mut self) { self.inner.unload(); }
            fn status(&self) -> EngineStatus { self.inner.status() }
        }
        for mode in ["complete", "stop", "failure"] {
            let dir = tempfile::tempdir().unwrap();
            let store = Store::new(dir.path());
            let (chat_id, message_id) = seed_chat(&store);
            let sink = Arc::new(RecordingSink::default());
            let release = Arc::new(AtomicBool::new(false));
            let rt = EngineRuntime::start(Box::new(Gated { inner: Scripted { pieces: vec![], loaded: false, fail_at: None }, release: release.clone(), fail: mode == "failure" }), store.clone(), sink.clone());
            rt.load(LoadRequest { model_id: "m".into(), model_name: "M".into(), path: "/fixture".into(), expected_sha256: None });
            wait_for(|| rt.is_loaded());
            let before = crate::work_guard::replies();
            rt.generate(GenerateRequest { images: vec![], local_only: true, chat_id: chat_id.clone(), message_id, messages: vec![], max_tokens: 8, deterministic: false });
            // generate() has returned to its caller, but the native reply is still running.
            wait_for(|| sink.snapshot().iter().any(|e| matches!(e, EngineEvent::Token { .. })));
            assert_eq!(crate::work_guard::replies(), before + 1, "quit must warn during {mode}");
            if mode == "stop" { rt.stop(); } else { release.store(true, Ordering::SeqCst); }
            wait_for(|| crate::work_guard::replies() == before);
            let chat = store.get_chat(&chat_id).unwrap().unwrap();
            assert!(!chat.generating);
            assert_eq!(chat.messages[1].text, "partial");
            assert_eq!(chat.messages[1].complete, mode == "complete");
            drop(rt);
        }
    }

    #[test]
    fn complete_is_emitted_only_after_the_answer_is_on_disk() {
        let store = Store::new(std::env::temp_dir().join(format!("hb-rt-{}", new_id())));
        let (chat_id, msg_id) = seed_chat(&store);
        let sink = Arc::new(DiskChecking {
            store: store.clone(),
            chat_id: chat_id.clone(),
            seen_on_disk_at_complete: Mutex::new(None),
            events: Mutex::new(vec![]),
        });
        let rt = EngineRuntime::start(
            Box::new(Scripted { pieces: vec!["Hel", "lo", " there"], loaded: false, fail_at: None }),
            store.clone(),
            sink.clone(),
        );
        rt.load(LoadRequest { model_id: "m".into(), model_name: "M".into(), path: "/x".into(), expected_sha256: None, });
        wait_for(|| rt.is_loaded());
        assert!(sink.events.lock().unwrap().iter().any(|e| matches!(e, EngineEvent::Ready { .. })));
        rt.generate(GenerateRequest { images: vec![], local_only: false,
            chat_id: chat_id.clone(),
            message_id: msg_id.clone(),
            messages: vec![],
            max_tokens: 8,
            deterministic: false,
        });
        wait_for(|| sink.events.lock().unwrap().iter().any(|e| matches!(e, EngineEvent::Complete { .. })));
        let ev = sink.events.lock().unwrap().clone();
        let complete = ev.iter().find_map(|e| match e {
            EngineEvent::Complete { persisted, tokens, .. } => Some((*persisted, *tokens)),
            _ => None,
        });
        assert_eq!(complete, Some((true, 3)));
        assert_eq!(
            sink.seen_on_disk_at_complete.lock().unwrap().as_deref(),
            Some("Hello there"),
            "the full answer was on disk BEFORE Complete was emitted"
        );
        let chat = store.get_chat(&chat_id).unwrap().unwrap();
        assert!(!chat.generating);
        assert!(chat.messages[1].complete);
        drop(rt);
    }

    #[test]
    fn stop_keeps_the_partial_and_reports_it() {
        // Keep generation in flight until Stop. A fast scripted answer can
        // finish between generate() and stop(), especially in release tests.
        struct WaitForStop(Scripted);
        impl Engine for WaitForStop {
            fn name(&self) -> &'static str { self.0.name() }
            fn load(&mut self, req: &LoadRequest, sink: Arc<dyn EngineSink>, cancel: &AtomicBool) -> Result<Loaded, EngineError> {
                self.0.load(req, sink, cancel)
            }
            fn generate(&mut self, req: &GenerateRequest, sink: Arc<dyn EngineSink>, stop: &AtomicBool) -> Result<GenerateOutcome, EngineError> {
                sink.emit(EngineEvent::Token {
                    chat_id: req.chat_id.clone(), message_id: req.message_id.clone(), text: "a".into(),
                });
                while !stop.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(1));
                }
                Ok(GenerateOutcome::Stopped { tokens: 1 })
            }
            fn unload(&mut self) { self.0.unload(); }
            fn status(&self) -> EngineStatus { self.0.status() }
        }
        let store = Store::new(std::env::temp_dir().join(format!("hb-rt-{}", new_id())));
        let (chat_id, msg_id) = seed_chat(&store);
        let sink = Arc::new(DiskChecking {
            store: store.clone(),
            chat_id: chat_id.clone(),
            seen_on_disk_at_complete: Mutex::new(None),
            events: Mutex::new(vec![]),
        });
        let rt = EngineRuntime::start(
            Box::new(WaitForStop(Scripted { pieces: vec![], loaded: false, fail_at: None })),
            store.clone(),
            sink.clone(),
        );
        rt.load(LoadRequest { model_id: "m".into(), model_name: "M".into(), path: "/x".into(), expected_sha256: None, });
        wait_for(|| rt.is_loaded());
        rt.generate(GenerateRequest { images: vec![], local_only: false,
            chat_id: chat_id.clone(),
            message_id: msg_id.clone(),
            messages: vec![],
            max_tokens: 8,
            deterministic: false,
        });
        wait_for(|| sink.events.lock().unwrap().iter().any(|e| matches!(e, EngineEvent::Token { .. })));
        rt.stop();
        wait_for(|| sink.events.lock().unwrap().iter().any(|e| matches!(e, EngineEvent::Stopped { .. })));
        let chat = store.get_chat(&chat_id).unwrap().unwrap();
        assert_eq!(chat.messages[1].text, "a", "the real partial answer is kept");
        assert!(chat.messages[1].stopped);
        assert!(!chat.messages[1].complete);
        drop(rt);
    }

    #[test]
    fn stopped_sidecar_that_unloads_clears_host_ready() {
        struct StopUnloads(Scripted);
        impl Engine for StopUnloads {
            fn name(&self) -> &'static str { self.0.name() }
            fn load(&mut self, req: &LoadRequest, sink: Arc<dyn EngineSink>, cancel: &AtomicBool) -> Result<Loaded, EngineError> { self.0.load(req, sink, cancel) }
            fn generate(&mut self, _: &GenerateRequest, _: Arc<dyn EngineSink>, _: &AtomicBool) -> Result<GenerateOutcome, EngineError> {
                self.0.unload(); Ok(GenerateOutcome::Stopped { tokens: 0 })
            }
            fn unload(&mut self) { self.0.unload(); }
            fn status(&self) -> EngineStatus { self.0.status() }
        }
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path().to_path_buf());
        let (chat_id, message_id) = seed_chat(&store);
        let sink = Arc::new(RecordingSink::default());
        let rt = EngineRuntime::start(Box::new(StopUnloads(Scripted { pieces:vec![], loaded:false, fail_at:None })), store, sink.clone());
        rt.load(LoadRequest { model_id:"m".into(), model_name:"M".into(), path:"/fixture".into(), expected_sha256: None, });
        wait_for(|| rt.is_loaded());
        rt.generate(GenerateRequest { images: vec![], deterministic: false, local_only: false, chat_id, message_id, messages:vec![], max_tokens:8 });
        wait_for(|| sink.snapshot().iter().any(|e| matches!(e, EngineEvent::Stopped { persisted:true, .. })));
        assert!(!rt.is_loaded());
        assert_eq!(rt.status().state, EngineStateKind::Idle);
        wait_for(|| sink.snapshot().iter().any(|e| matches!(e, EngineEvent::Unloaded)));
        let events = sink.snapshot();
        let stopped = events.iter().position(|e| matches!(e, EngineEvent::Stopped { persisted:true, .. })).unwrap();
        let unloaded = events.iter().position(|e| matches!(e, EngineEvent::Unloaded)).unwrap();
        assert!(stopped < unloaded, "save the partial before telling the UI to unload");
    }

    #[test]
    fn crash_mid_answer_keeps_text_and_unloads() {
        let store = Store::new(std::env::temp_dir().join(format!("hb-rt-{}", new_id())));
        let (chat_id, msg_id) = seed_chat(&store);
        let sink = Arc::new(RecordingSink::default());
        let rt = EngineRuntime::start(
            Box::new(Scripted { pieces: vec!["part", "ial", "x"], loaded: false, fail_at: Some(2) }),
            store.clone(),
            sink.clone(),
        );
        rt.load(LoadRequest { model_id: "m".into(), model_name: "M".into(), path: "/x".into(), expected_sha256: None, });
        wait_for(|| rt.is_loaded());
        rt.generate(GenerateRequest { images: vec![], local_only: false,
            chat_id: chat_id.clone(),
            message_id: msg_id.clone(),
            messages: vec![],
            max_tokens: 8,
            deterministic: false,
        });
        wait_for(|| sink.snapshot().iter().any(|e| matches!(e, EngineEvent::Crashed { .. })));
        let crashed = sink.snapshot().into_iter().find_map(|e| match e {
            EngineEvent::Crashed { oom, .. } => Some(oom),
            _ => None,
        });
        assert_eq!(crashed, Some(true), "OOM attributed from the backend's own message");
        assert!(!rt.is_loaded());
        let chat = store.get_chat(&chat_id).unwrap().unwrap();
        assert_eq!(chat.messages[1].text, "partial", "nothing written is lost");
        drop(rt);
    }

    /// An engine whose load takes a while and counts how often it ran.
    struct SlowLoad {
        loads: Arc<std::sync::atomic::AtomicU32>,
        loaded: bool,
    }

    impl Engine for SlowLoad {
        fn name(&self) -> &'static str {
            "slow"
        }
        fn load(&mut self, _req: &LoadRequest, _sink: Arc<dyn EngineSink>, _cancel: &AtomicBool) -> Result<Loaded, EngineError> {
            self.loaded = false;
            self.loads.fetch_add(1, Ordering::SeqCst);
            std::thread::sleep(Duration::from_millis(200));
            self.loaded = true;
            Ok(Loaded { device: Device::Cpu, gpu_layers: 0, gpu_expected: false, load_ms: 200 })
        }
        fn generate(&mut self, _req: &GenerateRequest, _sink: Arc<dyn EngineSink>, _stop: &AtomicBool) -> Result<GenerateOutcome, EngineError> {
            Ok(GenerateOutcome::Complete { tokens: 0, first_token_ms: None, history_complete: true, context_fill_pct: None })
        }
        fn unload(&mut self) {
            self.loaded = false;
        }
        fn status(&self) -> EngineStatus {
            let mut s = EngineStatus::idle("slow");
            if self.loaded {
                s.state = EngineStateKind::Ready;
            }
            s
        }
    }

    /// P1-15 finding: two callers asking for the same model (Library `Chat` +
    /// the chat screen's resume) queued two loads; the first `Ready` enabled the
    /// composer while the second load had cleared `loaded`, so `chat_send` was
    /// refused and the first message went nowhere. Now: one load, one Ready,
    /// and once Ready has been emitted the engine stays able to accept a message.
    #[test]
    fn builder_load_ticket_cannot_cancel_a_duplicate_or_replacement_load() {
        let store = Store::new(std::env::temp_dir().join(format!("hb-load-ticket-{}", new_id())));
        let sink = Arc::new(RecordingSink::default());
        let rt = EngineRuntime::start(Box::new(SlowLoad { loads: Arc::new(std::sync::atomic::AtomicU32::new(0)), loaded: false }), store, sink.clone());
        let req = |id: &str| LoadRequest { model_id:id.into(),model_name:id.into(),path:"/x".into(),expected_sha256:None };
        let first = rt.load_owned(req("first")).unwrap();
        assert!(rt.load_owned(req("first")).is_none(), "a duplicate has no cancellation ownership");
        let second = rt.load_owned(req("second")).unwrap();
        rt.cancel_owned_load(&first);
        assert!(!second.load(Ordering::SeqCst), "an old ticket must not cancel its replacement");
        wait_for(|| sink.snapshot().iter().any(|e| matches!(e,EngineEvent::Ready{model_id,..} if model_id=="second")));
        assert!(rt.is_loaded());
        drop(rt);
    }

    #[test]
    fn a_second_load_of_the_same_model_is_not_queued() {
        let store = Store::new(std::env::temp_dir().join(format!("hb-rt-{}", new_id())));
        let sink = Arc::new(RecordingSink::default());
        let loads = Arc::new(std::sync::atomic::AtomicU32::new(0));
        let rt = EngineRuntime::start(Box::new(SlowLoad { loads: loads.clone(), loaded: false }), store, sink.clone());
        let req = || LoadRequest { model_id: "m".into(), model_name: "M".into(), path: "/x".into(), expected_sha256: None, };
        assert!(rt.load(req()), "first load is queued");
        assert!(!rt.load(req()), "the same model while pending is not queued again");
        wait_for(|| sink.snapshot().iter().any(|e| matches!(e, EngineEvent::Ready { .. })));
        // Every moment after Ready, the engine accepts a message.
        for _ in 0..40 {
            assert!(rt.is_loaded(), "loaded must never drop after Ready");
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(loads.load(Ordering::SeqCst), 1);
        assert_eq!(sink.snapshot().iter().filter(|e| matches!(e, EngineEvent::Ready { .. })).count(), 1);
        // After it finished, a deliberate reload (e.g. `Start it again`) still works.
        assert!(rt.load(req()));
        wait_for(|| loads.load(Ordering::SeqCst) == 2 && rt.is_loaded());
        drop(rt);
    }

    #[test]
    fn cancel_clears_the_pending_load_so_the_model_can_be_asked_for_again() {
        let store = Store::new(std::env::temp_dir().join(format!("hb-rt-{}", new_id())));
        let sink = Arc::new(RecordingSink::default());
        let loads = Arc::new(std::sync::atomic::AtomicU32::new(0));
        let rt = EngineRuntime::start(Box::new(SlowLoad { loads: loads.clone(), loaded: false }), store, sink.clone());
        let req = || LoadRequest { model_id: "m".into(), model_name: "M".into(), path: "/x".into(), expected_sha256: None, };
        assert!(rt.load(req()));
        rt.cancel_load();
        assert!(rt.load(req()), "after Cancel the same model can be requested again");
        wait_for(|| loads.load(Ordering::SeqCst) == 2);
        drop(rt);
    }

    #[test]
    fn load_cancellation_remains_latched_when_a_new_request_is_queued(){
        struct HeldLoad{entered:std::sync::mpsc::Sender<String>,release:std::sync::mpsc::Receiver<()>,observed:std::sync::mpsc::Sender<(String,bool)>}
        impl Engine for HeldLoad{
            fn name(&self)->&'static str{"held"}
            fn load(&mut self,req:&LoadRequest,_:Arc<dyn EngineSink>,cancel:&AtomicBool)->Result<Loaded,EngineError>{self.entered.send(req.model_id.clone()).unwrap();self.release.recv_timeout(Duration::from_secs(3)).unwrap();let cancelled=cancel.load(Ordering::SeqCst);self.observed.send((req.model_id.clone(),cancelled)).unwrap();if cancelled{Err(EngineError::NotLoaded)}else{Ok(Loaded{device:Device::Cpu,gpu_layers:0,gpu_expected:false,load_ms:0})}}
            fn generate(&mut self,_:&GenerateRequest,_:Arc<dyn EngineSink>,_:&AtomicBool)->Result<GenerateOutcome,EngineError>{Err(EngineError::NotLoaded)}
            fn unload(&mut self){}
            fn status(&self)->EngineStatus{EngineStatus::idle("held")}
        }
        for explicit_cancel in [false,true]{
            let(entered,started)=std::sync::mpsc::channel();let(release,held)=std::sync::mpsc::channel();let(observed,checked)=std::sync::mpsc::channel();let sink=Arc::new(RecordingSink::default());
            let rt=EngineRuntime::start(Box::new(HeldLoad{entered,release:held,observed}),Store::new(std::env::temp_dir().join(format!("hb-cancel-{}",new_id()))),sink.clone());
            let req=|id:&str|LoadRequest{expected_sha256:None,model_id:id.into(),model_name:"Synthetic".into(),path:"unused".into()};
            rt.load(req("old"));assert_eq!(started.recv_timeout(Duration::from_secs(3)).unwrap(),"old");
            if explicit_cancel{rt.cancel_load();}let next_id=if explicit_cancel{"old"}else{"new"};assert!(rt.load(req(next_id)));release.send(()).unwrap();assert_eq!(checked.recv_timeout(Duration::from_secs(3)).unwrap(),("old".into(),true));
            assert_eq!(started.recv_timeout(Duration::from_secs(3)).unwrap(),next_id);assert!(!rt.load(req(next_id)),"Finishing the cancelled old request cannot erase the replacement's pending marker, even for the same model ID.");assert!(!sink.snapshot().iter().any(|event|matches!(event,EngineEvent::Ready{..})),"Cancelled old request cannot publish Ready before replacement finishes.");release.send(()).unwrap();assert_eq!(checked.recv_timeout(Duration::from_secs(3)).unwrap(),(next_id.into(),false));
            drop(rt);
        }
    }

    #[test]
    fn file_maintenance_waits_for_cancelled_loads_and_cleanup() {
        struct HeldLoad {
            entered: Sender<()>,
            release: Receiver<()>,
            unloading: Sender<()>,
            finish_unload: Receiver<()>,
        }
        impl Engine for HeldLoad {
            fn name(&self) -> &'static str { "held-storage-load" }
            fn load(&mut self, _: &LoadRequest, _: Arc<dyn EngineSink>, _: &AtomicBool) -> Result<Loaded, EngineError> {
                self.entered.send(()).unwrap();
                self.release.recv_timeout(Duration::from_secs(5)).unwrap();
                Err(EngineError::NotLoaded)
            }
            fn generate(&mut self, _: &GenerateRequest, _: Arc<dyn EngineSink>, _: &AtomicBool) -> Result<GenerateOutcome, EngineError> {
                Err(EngineError::NotLoaded)
            }
            fn unload(&mut self) {
                // Teardown can still touch mapped model bytes after load returns.
                if self.unloading.send(()).is_ok() {
                    self.finish_unload.recv_timeout(Duration::from_secs(5)).unwrap();
                }
            }
            fn status(&self) -> EngineStatus { EngineStatus::idle(self.name()) }
        }
        for unload in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let (entered, started) = channel();
            let (release, held) = channel();
            let (unloading, cleaning) = channel();
            let (finish_unload, cleanup) = channel();
            let rt = EngineRuntime::start(Box::new(HeldLoad {
                entered, release: held, unloading, finish_unload: cleanup,
            }), Store::new(dir.path().to_path_buf()), Arc::new(RecordingSink::default()));
            let req = |id: &str| LoadRequest {
                model_id: id.into(), model_name: "Synthetic".into(), path: "unused".into(), expected_sha256: None,
            };
            assert!(rt.load(req("first")));
            started.recv_timeout(Duration::from_secs(5)).unwrap();
            assert!(rt.load(req("queued")));
            if unload { rt.unload(); } else { rt.cancel_load(); }
            // Capture the result, then let the worker exit before asserting: a
            // failed regression must not strand the test in EngineRuntime::drop.
            let running = rt.has_model_or_load();
            let running_refused = rt.begin_file_maintenance().is_err();
            release.send(()).unwrap();
            cleaning.recv_timeout(Duration::from_secs(5)).unwrap();
            // The worker holds pending_load while unloading. The queued request
            // remains accounted for even after both pending intents were cleared.
            finish_unload.send(()).unwrap();
            started.recv_timeout(Duration::from_secs(5)).unwrap();
            let queued = rt.has_model_or_load();
            let queued_refused = rt.begin_file_maintenance().is_err();
            release.send(()).unwrap();
            cleaning.recv_timeout(Duration::from_secs(5)).unwrap();
            finish_unload.send(()).unwrap();
            if unload {
                cleaning.recv_timeout(Duration::from_secs(5)).unwrap();
                finish_unload.send(()).unwrap();
            }
            wait_for(|| !rt.has_model_or_load());
            let maintenance = rt.begin_file_maintenance().unwrap();
            assert!(!rt.load(req("blocked")), "maintenance must exclude new loads");
            drop(maintenance);
            drop(cleaning); // shutdown's final unload must not wait for the fixture.
            drop(rt);
            assert!(running && running_refused, "cancelled active load still owns model bytes");
            assert!(queued && queued_refused, "cancelled queued load still owns model bytes");
        }
    }

    /// Like the real engines, reports which model it holds.
    struct NamedScripted { inner: Scripted, id: Option<String> }
    impl Engine for NamedScripted {
        fn name(&self) -> &'static str { self.inner.name() }
        fn load(&mut self, req: &LoadRequest, sink: Arc<dyn EngineSink>, cancel: &AtomicBool) -> Result<Loaded, EngineError> {
            let loaded = self.inner.load(req, sink, cancel)?; self.id = Some(req.model_id.clone()); Ok(loaded)
        }
        fn generate(&mut self, req: &GenerateRequest, sink: Arc<dyn EngineSink>, stop: &AtomicBool) -> Result<GenerateOutcome, EngineError> { self.inner.generate(req, sink, stop) }
        fn unload(&mut self) { self.inner.unload(); self.id = None; }
        fn status(&self) -> EngineStatus { let mut s = self.inner.status(); s.model_id = self.id.clone(); s }
    }

    fn loaded_scripted(id: &str) -> (tempfile::TempDir, Mutex<Option<EngineRuntime>>, Arc<RecordingSink>) {
        let dir = tempfile::tempdir().unwrap();
        let sink = Arc::new(RecordingSink::default());
        let rt = EngineRuntime::start(Box::new(NamedScripted { inner: Scripted { pieces: vec![], loaded: false, fail_at: None }, id: None }), Store::new(dir.path().to_path_buf()), sink.clone());
        assert!(rt.load(LoadRequest { model_id: id.into(), model_name: id.into(), path: "/fixture".into(), expected_sha256: None }));
        wait_for(|| rt.is_loaded() && rt.outstanding_loads.load(Ordering::SeqCst) == 0);
        (dir, Mutex::new(Some(rt)), sink)
    }

    #[test]
    fn unload_wait_acks_after_model_dropped() {
        let (_dir, runtime, sink) = loaded_scripted("m");
        // The ack arrives only after the worker released the model and said so.
        unload_runtime_and_wait(&runtime, Duration::from_secs(5)).unwrap();
        let guard = runtime.lock().unwrap();
        let rt = guard.as_ref().unwrap();
        assert!(!rt.is_loaded(), "a returned wait means the model is no longer loaded");
        assert!(sink.snapshot().iter().any(|e| matches!(e, EngineEvent::Unloaded)), "Unloaded was emitted before the ack");
        assert!(rt.begin_file_maintenance().is_ok(), "files are free right after the wait");
    }

    #[test]
    fn unload_wait_stops_a_running_generation_first() {
        let (_dir, rt, _sink) = api_cancellation_fixture(false);
        let (tokens, done) = rt.begin_generate_api(vec![], 8, false).unwrap();
        wait_for(|| rt.is_busy());
        rt.unload_and_wait(Duration::from_secs(5)).unwrap();
        assert!(!rt.is_loaded());
        let result = EngineRuntime::wait_generate_api(tokens, done, None);
        assert!(matches!(result, Ok((GenerateOutcome::Stopped { .. }, _))), "the reply was stopped, not left running");
    }

    #[test]
    fn unload_wait_times_out_when_worker_busy() {
        struct HeldLoad { entered: Sender<()>, release: Receiver<()> }
        impl Engine for HeldLoad {
            fn name(&self) -> &'static str { "held-unload-wait" }
            fn load(&mut self, _: &LoadRequest, _: Arc<dyn EngineSink>, _: &AtomicBool) -> Result<Loaded, EngineError> {
                // A native load that cannot observe cancellation until it returns.
                self.entered.send(()).unwrap();
                let _ = self.release.recv_timeout(Duration::from_secs(5));
                Err(EngineError::NotLoaded)
            }
            fn generate(&mut self, _: &GenerateRequest, _: Arc<dyn EngineSink>, _: &AtomicBool) -> Result<GenerateOutcome, EngineError> { Err(EngineError::NotLoaded) }
            fn unload(&mut self) {}
            fn status(&self) -> EngineStatus { EngineStatus::idle(self.name()) }
        }
        let dir = tempfile::tempdir().unwrap();
        let (entered, started) = channel();
        let (release, held) = channel();
        let runtime = Mutex::new(Some(EngineRuntime::start(Box::new(HeldLoad { entered, release: held }), Store::new(dir.path().to_path_buf()), Arc::new(RecordingSink::default()))));
        assert!(runtime.lock().unwrap().as_ref().unwrap().load(LoadRequest { model_id: "m".into(), model_name: "M".into(), path: "unused".into(), expected_sha256: None }));
        started.recv_timeout(Duration::from_secs(5)).unwrap();
        let begun = std::time::Instant::now();
        assert_eq!(unload_runtime_and_wait(&runtime, Duration::from_millis(200)), Err(UNLOAD_TIMEOUT.to_string()));
        assert!(begun.elapsed() < Duration::from_secs(3), "the wait is bounded");
        // The shared runtime lock was not held across the wait.
        assert!(runtime.try_lock().is_ok());
        release.send(()).unwrap();
        // Once the worker is free, the same request finishes.
        unload_runtime_and_wait(&runtime, Duration::from_secs(5)).unwrap();
        assert!(!runtime.lock().unwrap().as_ref().unwrap().has_model_or_load());
    }

    #[test]
    fn delete_forever_of_loaded_model_unloads_first() {
        let (_dir, runtime, _sink) = loaded_scripted("m");
        // Before the fix every file change was refused while the model was loaded.
        let maintenance = begin_file_maintenance_for_delete(&runtime, "m", Duration::from_secs(5)).unwrap();
        assert!(!runtime.lock().unwrap().as_ref().unwrap().is_loaded());
        drop(maintenance);
    }

    #[test]
    fn delete_of_another_model_never_stops_the_running_one_silently() {
        let (_dir, runtime, _sink) = loaded_scripted("running");
        assert_eq!(begin_file_maintenance_for_delete(&runtime, "other", Duration::from_secs(5)).err().as_deref(), Some(MODEL_LOADED));
        assert!(runtime.lock().unwrap().as_ref().unwrap().is_loaded(), "only a click on Stop stops another model");
        unload_target_and_wait(&runtime, "other", Duration::from_secs(5)).unwrap();
        assert!(runtime.lock().unwrap().as_ref().unwrap().is_loaded());
        unload_target_and_wait(&runtime, "running", Duration::from_secs(5)).unwrap();
        assert!(!runtime.lock().unwrap().as_ref().unwrap().is_loaded());
    }

    #[test]
    fn target_delete_preserves_a_different_active_or_pending_model_during_switch() {
        let (_dir, runtime, sink) = loaded_scripted("loaded");
        {
            let guard = runtime.lock().unwrap();
            *guard.as_ref().unwrap().pending_load.lock().unwrap() = Some("replacement".into());
        }
        for id in ["loaded", "replacement"] {
            assert_eq!(unload_target_and_wait(&runtime, id, Duration::from_secs(5)), Err(MODEL_LOADED.into()));
        }
        let guard = runtime.lock().unwrap();
        let rt = guard.as_ref().unwrap();
        assert_eq!(rt.status().model_id.as_deref(), Some("loaded"));
        assert_eq!(rt.pending_load.lock().unwrap().as_deref(), Some("replacement"));
        assert!(!sink.snapshot().iter().any(|e| matches!(e, EngineEvent::Unloaded)));
    }

    #[test]
    fn file_maintenance_refuses_runtime_removed_during_shutdown() {
        struct HeldUnload {
            inner: Scripted,
            entered: Sender<()>,
            release: Receiver<()>,
        }
        impl Engine for HeldUnload {
            fn name(&self) -> &'static str { "held-shutdown" }
            fn load(&mut self, req: &LoadRequest, sink: Arc<dyn EngineSink>, cancel: &AtomicBool) -> Result<Loaded, EngineError> {
                self.inner.load(req, sink, cancel)
            }
            fn generate(&mut self, _: &GenerateRequest, _: Arc<dyn EngineSink>, _: &AtomicBool) -> Result<GenerateOutcome, EngineError> {
                Err(EngineError::NotLoaded)
            }
            fn unload(&mut self) {
                self.entered.send(()).unwrap();
                self.release.recv_timeout(Duration::from_secs(5)).unwrap();
                self.inner.unload();
            }
            fn status(&self) -> EngineStatus { self.inner.status() }
        }
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path().to_path_buf());
        store.update_session(|s| s.clean_shutdown = false).unwrap();
        let (entered, unloading) = channel();
        let (release, held) = channel();
        let runtime = Arc::new(Mutex::new(Some(EngineRuntime::start(Box::new(HeldUnload {
            inner: Scripted { pieces: vec![], loaded: false, fail_at: None }, entered, release: held,
        }), store.clone(), Arc::new(RecordingSink::default())))));
        // Ordinary idle maintenance still works and excludes a concurrent load.
        let request = || LoadRequest { model_id: "m".into(), model_name: "Synthetic".into(), path: "unused".into(), expected_sha256: None };
        let maintenance = begin_runtime_file_maintenance(&runtime).unwrap();
        assert!(!runtime.lock().unwrap().as_ref().unwrap().load(request()));
        drop(maintenance);
        assert!(runtime.lock().unwrap().as_ref().unwrap().load(request()));
        wait_for(|| runtime.lock().unwrap().as_ref().unwrap().is_loaded());
        let stopping = {
            let runtime = runtime.clone();
            let store = store.clone();
            std::thread::spawn(move || shutdown_session(&runtime, &store))
        };
        unloading.recv_timeout(Duration::from_secs(5)).unwrap();
        let removed = runtime.lock().unwrap().is_none();
        let refused = begin_runtime_file_maintenance(&runtime).is_err();
        // Always release native teardown before asserting the regression.
        release.send(()).unwrap();
        stopping.join().unwrap().unwrap();
        assert!(removed && refused, "runtime removal must not permit file deletion before the worker joins");
        assert!(begin_runtime_file_maintenance(&runtime).is_err());
        assert!(store.load_chats().unwrap().session.clean_shutdown);
    }

    #[test]
    fn pressure_has_hysteresis() {
        let t = 100u64;
        assert_eq!(pressure_transition(false, 5, t), Some(true));
        assert_eq!(pressure_transition(true, 10, t), None, "between thresholds: no flicker");
        assert_eq!(pressure_transition(true, 20, t), Some(false));
        assert_eq!(pressure_transition(false, 20, t), None);
    }

    #[test]
    fn shutdown_releases_worker_resources_before_clean_marker_and_preserves_six_messages() {
        struct OrderedExit {
            inner: Scripted,
            store: Store,
            events: Arc<Mutex<Vec<&'static str>>>,
        }
        impl Engine for OrderedExit {
            fn name(&self) -> &'static str { self.inner.name() }
            fn load(&mut self, req: &LoadRequest, sink: Arc<dyn EngineSink>, cancel: &AtomicBool) -> Result<Loaded, EngineError> {
                self.inner.load(req, sink, cancel)
            }
            fn generate(&mut self, req: &GenerateRequest, sink: Arc<dyn EngineSink>, stop: &AtomicBool) -> Result<GenerateOutcome, EngineError> {
                self.inner.generate(req, sink, stop)
            }
            fn unload(&mut self) {
                assert_eq!(std::thread::current().name(), Some("hb-engine"));
                assert!(!self.store.load_chats().unwrap().session.clean_shutdown);
                self.inner.unload();
                self.events.lock().unwrap().push("unload");
            }
            fn status(&self) -> EngineStatus { self.inner.status() }
        }
        impl Drop for OrderedExit {
            fn drop(&mut self) {
                assert!(!self.inner.loaded, "engine must unload before native owner drops");
                assert!(!self.store.load_chats().unwrap().session.clean_shutdown);
                self.events.lock().unwrap().push("drop");
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path().to_path_buf());
        let (chat_id, _) = seed_chat(&store);
        let mut chat = store.get_chat(&chat_id).unwrap().unwrap();
        chat.messages = (0..6).map(|i| ChatMessage { model_id: None, model_name: None, citations: vec![],
            id: format!("message-{i}"), role: if i % 2 == 0 { "user" } else { "assistant" }.into(),
            text: format!("Synthetic saved message {i}"), complete: true, length_limited: false, stopped: false,
        }).collect();
        chat.generating = false;
        store.flush_chat(&chat).unwrap();
        for _ in 0..3 {
            store.update_session(|s| { s.has_run_before = true; s.clean_shutdown = false; }).unwrap();
            let events = Arc::new(Mutex::new(Vec::new()));
            let engine = OrderedExit { inner: Scripted { pieces: vec![], loaded: false, fail_at: None }, store: store.clone(), events: events.clone() };
            let rt = EngineRuntime::start(Box::new(engine), store.clone(), Arc::new(RecordingSink::default()));
            rt.load(LoadRequest { model_id: "m".into(), model_name: "Synthetic".into(), path: "unused".into(), expected_sha256: None, });
            wait_for(|| rt.is_loaded());
            let runtime = Mutex::new(Some(rt));
            shutdown_session(&runtime, &store).unwrap();
            assert!(runtime.lock().unwrap().is_none());
            assert_eq!(*events.lock().unwrap(), vec!["unload", "drop"]);
            let reopened = Store::new(dir.path().to_path_buf());
            assert!(reopened.load_chats().unwrap().session.clean_shutdown);
            assert_eq!(reopened.get_chat(&chat_id).unwrap().unwrap().messages, chat.messages);
        }
    }

    #[test]
    fn shutdown_cancels_generation_and_persists_partial_before_clean_marker() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path().to_path_buf());
        store.update_session(|s| s.clean_shutdown = false).unwrap();
        let (chat_id, message_id) = seed_chat(&store);
        let sink = Arc::new(RecordingSink::default());
        let rt = EngineRuntime::start(Box::new(ApiUntilStopped {
            inner: Scripted { pieces: vec![], loaded: false, fail_at: None }, first: true, unload_on_stop: false,
        }), store.clone(), sink.clone());
        rt.load(LoadRequest { model_id: "m".into(), model_name: "Synthetic".into(), path: "unused".into(), expected_sha256: None, });
        wait_for(|| rt.is_loaded());
        rt.generate(GenerateRequest { images: vec![], deterministic: false, local_only: false, chat_id: chat_id.clone(), message_id: message_id.clone(), messages: vec![], max_tokens: 16 });
        wait_for(|| sink.snapshot().iter().any(|e| matches!(e, EngineEvent::Token { .. })));
        shutdown_session(&Mutex::new(Some(rt)), &store).unwrap();
        let saved = store.get_chat(&chat_id).unwrap().unwrap();
        assert_eq!(saved.messages.last().unwrap().text, "partial");
        assert!(saved.messages.last().unwrap().stopped);
        assert!(!saved.generating);
        assert!(store.load_chats().unwrap().session.clean_shutdown);
        assert!(sink.snapshot().iter().any(|e| matches!(e, EngineEvent::Stopped { persisted: true, .. })));
    }

    #[test]
    fn shutdown_with_failed_worker_does_not_mark_session_clean() {
        struct FailedUnload;
        impl Engine for FailedUnload {
            fn name(&self) -> &'static str { "failed-unload" }
            fn load(&mut self, _: &LoadRequest, _: Arc<dyn EngineSink>, _: &AtomicBool) -> Result<Loaded, EngineError> { Err(EngineError::NotLoaded) }
            fn generate(&mut self, _: &GenerateRequest, _: Arc<dyn EngineSink>, _: &AtomicBool) -> Result<GenerateOutcome, EngineError> { Err(EngineError::NotLoaded) }
            fn unload(&mut self) { panic!("synthetic teardown failure"); }
            fn status(&self) -> EngineStatus { EngineStatus::idle(self.name()) }
        }
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path().to_path_buf());
        store.update_session(|s| s.clean_shutdown = false).unwrap();
        let rt = EngineRuntime::start(Box::new(FailedUnload), store.clone(), Arc::new(RecordingSink::default()));
        assert!(shutdown_session(&Mutex::new(Some(rt)), &store).is_err());
        assert!(!store.load_chats().unwrap().session.clean_shutdown);
    }

    #[test]
    fn pressure_kernel_level_overrides_available_ratio() {
        assert_eq!(pressure_level_transition(false, Some(1), 1, 100), None);
        assert_eq!(pressure_level_transition(true, Some(1), 1, 100), Some(false));
        for level in [2, 4] {
            assert_eq!(pressure_level_transition(false, Some(level), 90, 100), Some(true));
            assert_eq!(pressure_level_transition(true, Some(level), 90, 100), None);
        }
    }

    #[test]
    fn pressure_kernel_levels_do_not_repeat_transitions() {
        let mut active = false;
        for (level, expected) in [
            (1, None),
            (2, Some(true)),
            (4, None),
            (2, None),
            (1, Some(false)),
            (1, None),
        ] {
            let next = pressure_level_transition(active, Some(level), 10, 100);
            assert_eq!(next, expected, "kernel level {level}");
            if let Some(next) = next {
                active = next;
            }
        }
    }

    #[test]
    fn available_memory_is_never_zero_when_total_ram_exists() {
        let mut sys = sysinfo::System::new();
        sys.refresh_memory();
        let total = sys.total_memory();
        assert!(total > 0, "host must report total memory");
        let available = available_memory_bytes(&sys);
        assert!(available > 0, "usable RAM must not read as 0 when total={total}");
        assert!(available <= total);
    }

    #[test]
    fn pressure_missing_kernel_level_keeps_ratio_hysteresis() {
        for level in [None, Some(0), Some(3)] {
            assert_eq!(pressure_level_transition(false, level, 5, 100), Some(true));
            assert_eq!(pressure_level_transition(false, level, 8, 100), None);
            assert_eq!(pressure_level_transition(true, level, 10, 100), None);
            assert_eq!(pressure_level_transition(true, level, 15, 100), None);
            assert_eq!(pressure_level_transition(true, level, 20, 100), Some(false));
            assert_eq!(pressure_level_transition(false, level, 5, 0), None);
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn pressure_macos_reader_smoke() {
        let level = macos_memory::pressure_level().expect("kernel memory pressure sysctl");
        assert!(matches!(level, 1 | 2 | 4), "unexpected kernel pressure level: {level}");
        let available = macos_memory::available_memory().expect("host_statistics64 available memory");
        let mut sys = sysinfo::System::new();
        sys.refresh_memory();
        let shared_available = available_memory_bytes(&sys);
        assert!(shared_available > 0 && shared_available <= sys.total_memory());
        assert!(
            available > 0 && available <= sys.total_memory(),
            "sane available bytes: {available}"
        );
        eprintln!(
            "macOS pressure level={level}, available={available}, total={}, sysinfo_available={}",
            sys.total_memory(),
            sys.available_memory()
        );
    }
}

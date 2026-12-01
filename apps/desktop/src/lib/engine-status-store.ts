import type { Api, EngineEvent, EngineStatus } from "./api";

/** Live display status only. Never used as permission to load/run/download. */
export function createEngineStatusStore(bridge: Pick<Api, "engineStatus" | "onEngineEvent">) {
  const listeners = new Set<() => void>();
  let snapshot: EngineStatus | null = null;
  let epoch = 0;
  let revision = 0;
  let ready = false;
  let subscribing = false;
  let reading = false;
  let dirty = false;
  let firstTokenSeen = false;
  let unlisten: (() => void) | undefined;
  const publish = (value: EngineStatus | null) => {
    snapshot = value;
    listeners.forEach(listener => listener());
  };
  const refresh = () => {
    if (!ready || reading || !listeners.size) return;
    const run = epoch;
    const version = revision;
    dirty = false;
    reading = true;
    void Promise.resolve().then(() => bridge.engineStatus()).then(value => {
      if (epoch === run && revision === version && listeners.size) publish(value);
    }, () => {
      if (epoch === run && revision === version && listeners.size) {
        firstTokenSeen = false;
        publish(null);
      }
    }).finally(() => {
      if (epoch !== run) return;
      reading = false;
      if (dirty) refresh();
    });
  };
  const invalidate = () => { revision++; dirty = true; refresh(); };
  const event = (value: EngineEvent) => {
    if (value.type === "token") {
      // Native has no generation-start event. Read the first token's state,
      // then let the generation's completion/stop/error event refresh it.
      if (firstTokenSeen) return;
      firstTokenSeen = true;
    } else if (value.type !== "memoryPressure") firstTokenSeen = false;
    invalidate();
  };
  const start = () => {
    subscribing = true;
    const run = ++epoch;
    void Promise.resolve().then(() => bridge.onEngineEvent(value => {
      if (epoch === run && listeners.size) event(value);
    })).then(stop => {
      if (epoch !== run || !listeners.size) { stop(); return; }
      unlisten = stop;
      ready = true;
      invalidate(); // Subscribe before reading; no transition gap.
    }).catch(() => { if (epoch === run && listeners.size) publish(null); })
      .finally(() => { if (epoch === run) subscribing = false; });
  };
  const stop = () => {
    epoch++;
    try { void Promise.resolve(unlisten?.()).catch(() => {}); } catch {
      // A failed native unsubscribe cannot keep a retired epoch alive.
    } finally {
      unlisten = undefined;
      snapshot = null;
      ready = subscribing = reading = dirty = firstTokenSeen = false;
    }
  };
  return {
    getSnapshot: () => snapshot,
    subscribe(listener: () => void) {
      listeners.add(listener);
      if (!ready && !subscribing) start();
      let subscribed = true;
      return () => {
        if (!subscribed) return;
        subscribed = false;
        listeners.delete(listener);
        if (!listeners.size) stop();
      };
    },
  };
}

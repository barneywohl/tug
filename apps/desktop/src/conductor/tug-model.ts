export const TUG_MODEL_EVENT = "hb:tug-model-changed";

export type TugLocalModel = { modelId: string; name: string };
export const TUG_LOCAL_MODEL_KEY = "hb:tug:local-model";
export function readTugLocalModel(): TugLocalModel | null {
  try {
    const raw = JSON.parse(localStorage.getItem(TUG_LOCAL_MODEL_KEY) || "null");
    return raw && typeof raw.modelId === "string" && raw.modelId && typeof raw.name === "string" ? { modelId: raw.modelId, name: raw.name } : null;
  } catch { return null; }
}
export function saveTugLocalModel(next: TugLocalModel | null) {
  try { if (next) localStorage.setItem(TUG_LOCAL_MODEL_KEY, JSON.stringify({ modelId: next.modelId, name: next.name })); else localStorage.removeItem(TUG_LOCAL_MODEL_KEY); } catch { /* private window */ }
  try { window.dispatchEvent(new Event(TUG_MODEL_EVENT)); } catch { /* no window */ }
}

/** Something in the Library changed (a delete): listeners re-check the model they use. */
export function announceTugModelChange() {
  try { window.dispatchEvent(new Event(TUG_MODEL_EVENT)); } catch { /* no window */ }
}

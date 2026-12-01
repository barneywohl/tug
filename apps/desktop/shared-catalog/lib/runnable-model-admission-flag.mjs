// HUGGING_BAY_RUNNABLE_MODEL_ADMISSION=1 enables standalone local-chat admission
// (draft sidecars, auxiliary weights, implausible param/size pairs). Default OFF.
export function runnableModelAdmissionEnabled(env = process.env) {
  return env?.HUGGING_BAY_RUNNABLE_MODEL_ADMISSION === "1";
}

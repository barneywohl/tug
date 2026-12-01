import type { Device, EngineStatus } from "../lib/api";

type Model = { id: string; name: string };

/** Restore a real loaded engine when Chat remounts; otherwise keep the normal load path. */
export async function resumeChatEngine({ readStatus, currentModel, isCurrent, shouldReload, restoreReady, load }: {
  readStatus: () => Promise<EngineStatus>;
  currentModel: () => Model | null;
  isCurrent: () => boolean;
  /** Explicit placement requests can replace a ready local instance of the same model. */
  shouldReload?: (model: Model) => boolean | Promise<boolean>;
  restoreReady: (model: Model, device: Device, gpuExpected: boolean) => void;
  load: (model: Model) => void;
}): Promise<void> {
  const status = await readStatus().catch(() => null);
  if (!isCurrent()) return;
  const model = currentModel();
  if (!model) return;
  if (status?.state === "ready" && status.modelId === model.id && status.modelName !== null && status.device !== null) {
    if (shouldReload) {
      const reload = await shouldReload(model);
      // The placement check may await native state. It cannot revive a stale
      // status or an older Library selection after a newer engine event.
      if (!isCurrent() || currentModel()?.id !== model.id) return;
      if (reload) { load(model); return; }
    }
    restoreReady({ id: status.modelId, name: status.modelName }, status.device, status.gpuExpected);
  } else {
    load(model);
  }
}

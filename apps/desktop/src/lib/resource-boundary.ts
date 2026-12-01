const gb = (bytes: number | null | undefined) => typeof bytes === "number" && Number.isFinite(bytes) && bytes > 0 ? `${(bytes / 1e9).toLocaleString(undefined, { maximumFractionDigits: 1 })} GB` : null;
export function localModelBoundary({ diskBytes, freeBytes, memoryBytes, machineBytes }: { diskBytes?: number | null; freeBytes?: number | null; memoryBytes?: number | null; machineBytes?: number | null }) {
  const free = freeBytes === 0 ? "0 GB" : gb(freeBytes);
  return `For local use here; disk ${gb(diskBytes) || "size unknown"} / ${free ? `${free} free` : "free space unknown"}; memory ${gb(memoryBytes) ? `~${gb(memoryBytes)} estimated` : "need unknown"} / ${gb(machineBytes) || "device unknown"}; model checks and downloads contact Hugging Bay and the file host.`;
}
export function teachBoundary(hardware?: Record<string, unknown>) {
  const need = typeof hardware?.needGB === "number" && Number.isFinite(hardware.needGB) && hardware.needGB > 0 ? `~${hardware.needGB} GB` : "need unknown";
  const have = typeof hardware?.haveGB === "number" && Number.isFinite(hardware.haveGB) && hardware.haveGB > 0 ? `${hardware.haveGB} GB here` : "device memory unknown";
  return `Teaches here; memory ${need} / ${have}, disk need unmeasured; examples stay on this computer.`;
}

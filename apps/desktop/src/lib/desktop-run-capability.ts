import { invoke } from "@tauri-apps/api/core";
import { isTauri } from "./tauri";
import { textChatPlan } from './automatic-runtime';
import {
  browserPreviewRuntime,
  desktopRunConfirmationLine,
  projectDownloadPlanDocument,
  mapNativeInstalledRuntime,
  DESKTOP_ENGINE_CONTEXT_TOKENS,
} from "../../shared-catalog/lib/desktop-run-capability.mjs";
import { DESKTOP_RUN_PLAN_SCHEMA, planDesktopChatRun } from "../../shared-catalog/lib/desktop-run-plan.mjs";
import { clusterProtoBuildEnabled } from "../cluster/clusterProto";
import { selectDefaultDownload, type DownloadFile } from "../../shared-catalog/lib/default-download.mjs";

export type DesktopRunPlanResult = {
  schemaVersion: string;
  status: string;
  reason: string;
  selection: Record<string, unknown> | null;
};

export type InstalledRuntime = {
  id: string;
  version: string;
  available: boolean;
  chatArchitectures: string[];
};

export type PlannerFitRow = {
  path: string;
  sha256: string;
  sizeBytes: number;
  contextTokens: number;
  fit: { class: string; needsBytes: number; machineBytes: number };
};

export { desktopRunConfirmationLine, DESKTOP_ENGINE_CONTEXT_TOKENS };

const digest = (value: unknown): string | null => typeof value === "string" && /^[a-f0-9]{64}$/i.test(value) ? value.toLowerCase() : null;

/** Only context metadata bound to this exact weight/template can lower the cap. */
export function boundedChatContext(file: unknown, maximum = DESKTOP_ENGINE_CONTEXT_TOKENS): number {
  if (!file || typeof file !== "object" || Array.isArray(file)) return maximum;
  const candidate = file as Record<string, unknown>;
  const contract = (candidate.run as { chatContract?: Record<string, unknown> } | undefined)?.chatContract;
  const sha = digest(candidate.sha256);
  if (!sha || contract?.available !== true || digest(contract.sourceFileSha256) !== sha
    || !digest(contract.templateSha256) || typeof contract.architecture !== "string" || !contract.architecture
    || !Number.isSafeInteger(contract.contextLength) || Number(contract.contextLength) < 1) return maximum;
  return Math.min(maximum, Number(contract.contextLength));
}

export async function installedRuntime(): Promise<InstalledRuntime> {
  if (isTauri) return invoke<InstalledRuntime>("desktop_installed_runtime");
  return browserPreviewRuntime({ available: false });
}

export async function fitRowsForPlan(plan: Record<string, unknown>, contextTokens?: number): Promise<PlannerFitRow[]> {
  if (isTauri) {
    return invoke<PlannerFitRow[]>("desktop_fit_rows_for_plan", {
      planJson: JSON.stringify(plan),
      contextTokens: contextTokens ?? 4096,
    });
  }
  return [];
}

/** Plan chat confirmation from a fresh download-plan document and native evidence. */
export async function planChatConfirmation({
  downloadPlan,
  target = null,
  contextTokens = 4096,
}: {
  downloadPlan: Record<string, unknown>;
  machineBytes: number;
  target?: {
    model: string;
    repo: string;
    file: string;
    sha256?: string;
    variant?: string;
    runtime?: 'gguf' | 'mlx';
  } | null;
  contextTokens?: number;
}): Promise<DesktopRunPlanResult> {
  // Recheck the same exact-file text receipt during preparation as in Open.
  // This projection retains all remote execution/readiness and native checks.
  downloadPlan = textChatPlan(downloadPlan, null);
  // Exact website/file choices stay GGUF. Only native installed metadata can
  // contribute an MLX variant; the remote plan cannot supply a local path/pin.
  if (isTauri && !target && downloadPlan.artifactId && downloadPlan.artifact) {
    const artifact = downloadPlan.artifact as { repo?: string; task?: string | null; type?: string };
    const blocked = [downloadPlan, artifact, downloadPlan.serve].some(value => {
      const v = value as Record<string, unknown> | undefined;
      return v?.executionPolicy === "blocked" || v?.authorityMode === "private-download-only"
        || [v?.stale, v?.degraded, v?.partial, v?.unconfirmed].includes(true);
    });
    const localChatTask = artifact.task === "text-generation"
      || ((artifact.task == null || artifact.task === "") && artifact.type === "llm");
    if (!blocked && localChatTask && artifact.repo) {
      const local = await invoke<DesktopRunPlanResult | null>("desktop_local_mlx_plan", {
        artifactId: downloadPlan.artifactId, repo: artifact.repo, contextTokens,
      }).catch(() => null);
      if (local) return local;
    }
  }
  const runtime = await installedRuntime();
  const projected = projectDownloadPlanDocument(downloadPlan);
  const maximum = Math.min(contextTokens, DESKTOP_ENGINE_CONTEXT_TOKENS);
  const files = Array.isArray(projected?.files) ? projected.files.filter((file): file is Record<string, unknown> & DownloadFile =>
    !!file && typeof file === "object" && !Array.isArray(file)) : [];
  const artifact = projected?.artifact as Record<string, unknown> | undefined;
  const selectedFile = target ? files.find(file => file.path === target.file) : null;
  const initialContext = selectedFile ? boundedChatContext(selectedFile, maximum) : maximum;
  const rows = await fitRowsForPlan(downloadPlan, initialContext);
  // Missing native rows stay missing. Preview RAM arithmetic cannot become
  // evidence that a file fits a real device, nor rebind a stale fit to new bytes.
  let result = planDesktopChatRun({
    downloadPlan: projected,
    runtime: mapNativeInstalledRuntime(runtime),
    fits: rows,
    target,
    contextTokens: initialContext,
  });
  // The usual default may exclude a short-context model such as TinyLlama.
  // Evaluate each such file through the SAME exact-target planner, then keep
  // the existing quant ranking among all fully validated ready candidates.
  if (!target) {
    const candidates: DesktopRunPlanResult[] = [result];
    const fitsByContext = new Map<number, PlannerFitRow[]>([[initialContext, rows]]);
    for (const file of files) {
      const bounded = boundedChatContext(file, maximum);
      if (bounded >= maximum || typeof file.path !== "string") continue;
      let fits = fitsByContext.get(bounded);
      if (!fits) { fits = await fitRowsForPlan(downloadPlan, bounded); fitsByContext.set(bounded, fits); }
      candidates.push(planDesktopChatRun({
        downloadPlan: projected, runtime: mapNativeInstalledRuntime(runtime), fits,
        target: { model: projected?.artifactId, repo: artifact?.repo, file: file.path }, contextTokens: bounded,
      }));
    }
    const ready = candidates.filter(candidate => candidate.status === "ready_to_download" && candidate.selection);
    const readyFiles = ready.map(candidate => files.find(file => file.path === candidate.selection?.path))
      .filter((file): file is Record<string, unknown> & DownloadFile => !!file);
    const chosen = selectDefaultDownload(readyFiles, { inventory: files });
    if (chosen) result = ready.find(candidate => candidate.selection?.path === chosen.primary.path)!;
    else if (candidates.length > 1) {
      // Preserve the core's conservative uncertainty ordering when nothing runs.
      result = ["unknown", "too_big", "unavailable", "unsupported", "conflict"]
        .map(status => candidates.find(candidate => candidate.status === status)).find(Boolean) ?? result;
    }
  }
  if (result.schemaVersion !== DESKTOP_RUN_PLAN_SCHEMA) {
    throw new Error("desktop_run_plan_schema_mismatch");
  }
  if (clusterProtoBuildEnabled() && isTauri && result.status === "too_big") {
    const cluster = await invoke<{
      enabled: boolean;
      combinedBudgetBytes: number;
      pairedCount: number;
    } | null>("desktop_cluster_planner_context").catch(() => null);
    if (cluster?.enabled && Number.isSafeInteger(cluster.combinedBudgetBytes)
      && cluster.combinedBudgetBytes > 0 && cluster.pairedCount > 0) {
      // Re-run the same identity, readiness and architecture checks for each
      // exact file. A capacity estimate must never select an unverified sibling.
      const budget = cluster.combinedBudgetBytes;
      const candidates: DesktopRunPlanResult[] = [planDesktopChatRun({
        downloadPlan: projected, runtime: mapNativeInstalledRuntime(runtime), fits: rows,
        target, contextTokens: initialContext, clusterBudgetBytes: budget,
      })];
      if (!target) {
        const fitsByContext = new Map<number, PlannerFitRow[]>([[initialContext, rows]]);
        for (const file of files) {
          const bounded = boundedChatContext(file, maximum);
          if (bounded >= maximum || typeof file.path !== "string") continue;
          let fits = fitsByContext.get(bounded);
          if (!fits) { fits = await fitRowsForPlan(downloadPlan, bounded); fitsByContext.set(bounded, fits); }
          candidates.push(planDesktopChatRun({
            downloadPlan: projected, runtime: mapNativeInstalledRuntime(runtime), fits,
            target: { model: projected?.artifactId, repo: artifact?.repo, file: file.path },
            contextTokens: bounded, clusterBudgetBytes: budget,
          }));
        }
      }
      const ready = candidates.filter(candidate => candidate.status === "ready_across_computers" && candidate.selection);
      const readyFiles = ready.map(candidate => files.find(file => file.path === candidate.selection?.path))
        .filter((file): file is Record<string, unknown> & DownloadFile => !!file);
      const chosen = selectDefaultDownload(readyFiles, { selectedPath: target?.file || "", inventory: files });
      if (chosen) result = ready.find(candidate => candidate.selection?.path === chosen.primary.path)!;
    }
  }
  return result as DesktopRunPlanResult;
}

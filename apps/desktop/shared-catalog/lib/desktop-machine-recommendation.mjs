// Single source for desktop hardware → /api/agents/find-model chat recommendations.
// Pure helpers: machine facts → hardware query, API document → UI copy.

import { detectQuant, normalizeQuant } from "./fit-check.mjs";

const RTX_VRAM_GB = Object.freeze({
  4090: 24,
  4080: 16,
  4070: 12,
  4060: 8,
  3090: 24,
  3080: 10,
  3070: 8,
  3060: 12,
});

const PACE_BY_TIER = Object.freeze({
  "likely-fits": "fast",
  tight: "tight",
  "likely-too-big": "heavy",
  unknown: "unknown",
});

/** Map measured desktop facts to the hardware= query find-model understands. */
export function machineFactsToHardwareQuery(facts = {}) {
  const osFamily = String(facts.osFamily || "").toLowerCase();
  const memoryGb = Number(facts.memoryGb);
  if (!Number.isFinite(memoryGb) || memoryGb < 1) return null;
  const chip = String(facts.chip || "").toLowerCase();
  const accelerator = String(facts.accelerator || "cpu").toLowerCase();
  const gpuLibsPresent = facts.gpuLibsPresent === true;

  const rtx = chip.match(/\brtx\s*(\d{4})\b/);
  if (rtx) {
    const vram = RTX_VRAM_GB[Number(rtx[1])];
    if (vram) return `rtx${rtx[1]}-${vram}`;
  }

  if (osFamily === "macos" && /apple m\d/.test(chip) && gpuLibsPresent) {
    return `apple ${Math.round(memoryGb)}gb`;
  }
  if (osFamily === "macos") {
    if (memoryGb <= 8) return "8gb-laptop";
    if (memoryGb <= 16) return "16gb-laptop";
    return `${Math.round(memoryGb)}gb ram`;
  }

  if ((accelerator === "cuda" || accelerator === "vulkan" || accelerator === "metal") && gpuLibsPresent) {
    if (memoryGb <= 8) return "8gb-laptop";
    if (memoryGb <= 16) return "16gb-laptop";
    return `${Math.round(memoryGb)}gb ram`;
  }

  if (memoryGb <= 8) return "8gb-laptop";
  if (memoryGb <= 16) return "16gb-laptop";
  return `${Math.round(memoryGb)}gb ram`;
}

export function findModelChatUrl(baseUrl, hardwareQuery, osFamily) {
  if (!hardwareQuery) return null;
  const base = String(baseUrl || "https://huggingbay.xyz").replace(/\/$/, "");
  const params = new URLSearchParams({ task: "chat", hardware: hardwareQuery, limit: "3" });
  const os = String(osFamily || "").toLowerCase();
  if (os === "macos" || os === "windows" || os === "linux") params.set("os", os);
  return `${base}/api/agents/find-model?${params}`;
}

function shortRepoName(repo = "") {
  const tail = String(repo).split("/").pop() || String(repo);
  return tail.replace(/-gguf$/i, "").replace(/-instruct$/i, "").replace(/_/g, " ");
}

function displayQuant(quant, filePath = "") {
  const key = normalizeQuant(quant || detectQuant(filePath) || "");
  if (!key) return "";
  if (key.startsWith("q")) {
    const head = key.split("_")[0];
    return head.toUpperCase().replace("Q", "Q");
  }
  return key.toUpperCase();
}

export function paceLabel(fitTier) {
  return PACE_BY_TIER[String(fitTier || "unknown")] || "unknown";
}

/** Primary headline: "Best for this Mac: Qwen2.5-7B Q4 - fast" (no em dash). */
export function formatBestHeadline(machineLabel, pick) {
  if (!pick || typeof pick !== "object") return null;
  const repo = pick.repo || pick.name || "";
  const file = pick.memory?.recommendedFile;
  const model = shortRepoName(repo);
  const quant = displayQuant(file?.quant, file?.path);
  const pace = paceLabel(pick.memory?.fitTier);
  const label = String(machineLabel || "this device").trim();
  const core = [model, quant].filter(Boolean).join(" ");
  if (!core) return null;
  return `Best for ${label}: ${core} - ${pace}`;
}

export function formatWhyLine(doc, pick) {
  if (!pick) return null;
  const fromPick = String(pick.why || "").trim();
  if (fromPick) return fromPick.split(/\.\s+/)[0].replace(/\.$/, "") + ".";
  const fromDoc = String(doc?.bestPickReason || "").trim();
  if (fromDoc) return fromDoc.split(/\.\s+/)[0].replace(/\.$/, "") + ".";
  const tier = pick.memory?.fitTier;
  if (tier === "likely-fits") return "Largest ready chat file that fits this memory budget with headroom.";
  if (tier === "tight") return "Fits, but memory will be tight at this file size.";
  if (tier === "likely-too-big") return "This pick may be too large for comfortable chat on this machine.";
  return "Capacity estimate only; download and runtime support are not guaranteed.";
}

export function collectAlternativePicks(doc, best) {
  const bestId = best?.artifactId || best?.id;
  const out = [];
  const seen = new Set();
  const push = (row, slot) => {
    const id = row?.artifactId || row?.id;
    if (!id || id === bestId || seen.has(id)) return;
    seen.add(id);
    out.push({ ...row, slot });
  };
  const contract = doc?.resultContract || {};
  push(contract.fasterLighter, "lighter");
  push(contract.higherQuality, "higher-quality");
  for (const row of doc?.candidates || []) push(row, "candidate");
  return out.slice(0, 4);
}

export function formatAlternativeLine(pick) {
  const repo = pick?.repo || pick?.name || "Model";
  const file = pick?.memory?.recommendedFile;
  const quant = displayQuant(file?.quant, file?.path);
  const pace = paceLabel(pick?.memory?.fitTier);
  const bits = [shortRepoName(repo), quant, pace].filter(Boolean);
  return bits.join(" · ");
}

export function projectDesktopRecommendation(doc, machineLabel) {
  const best = doc?.bestPick || doc?.recommendation || doc?.resultContract?.bestOverall || null;
  return {
    hardwareQuery: doc?.input?.hardware || null,
    headline: formatBestHeadline(machineLabel, best),
    why: formatWhyLine(doc, best),
    best,
    alternatives: collectAlternativePicks(doc, best),
    degraded: Boolean(doc?.degraded),
    guidance: Array.isArray(doc?.guidance) ? doc.guidance : [],
  };
}

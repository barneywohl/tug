// FitCheck — the "will this model run on my GPU?" calculator core.
//
// Pure, dependency-free, deterministic, no I/O. The server wires this up to
// artifact docs (name, sizeBytes, files[]) to answer capacity questions.
// Numbers here are engineering heuristics for local/self-hosted inference
// (llama.cpp / GGUF-style weights + an fp16 KV cache), not hard guarantees —
// they aim to be within a few percent for planning, and every non-obvious
// default is documented inline.

// Curated GPU / accelerator specs. `vramGb` is usable device memory; `unified`
// marks Apple silicon and CPU-RAM targets where the same pool holds weights,
// KV cache, and the rest of the system (so real headroom is lower than vramGb).
export const gpuSpecs = [
  // Hardware-honest finder (think-tank P0 #1, DECISION 2026-09-19): the 8GB
  // laptop with no dedicated GPU is the canonical persona and is listed FIRST.
  // `family: "cpu"` routes it through the CPU-RAM usable-memory model.
  { id: "laptop-8", label: "8GB laptop (no dedicated GPU)", vramGb: 8, unified: true, family: "cpu" },
  { id: "laptop-16", label: "16GB laptop (no dedicated GPU)", vramGb: 16, unified: true, family: "cpu" },
  { id: "t4-16", label: "NVIDIA T4 16GB (free Colab)", vramGb: 16 },
  { id: "l4-24", label: "NVIDIA L4 24GB", vramGb: 24 },
  { id: "rtx3060-12", label: "RTX 3060 12GB", vramGb: 12 },
  { id: "rtx4080-16", label: "RTX 4080 16GB", vramGb: 16 },
  { id: "rtx3090-24", label: "RTX 3090 24GB", vramGb: 24 },
  { id: "rtx4090-24", label: "RTX 4090 24GB", vramGb: 24 },
  { id: "a100-40", label: "A100 40GB", vramGb: 40 },
  { id: "a100-80", label: "A100 80GB", vramGb: 80 },
  { id: "h100-80", label: "H100 80GB", vramGb: 80 },
  { id: "apple-m-16", label: "Apple M-series 16GB (unified)", vramGb: 16, unified: true, family: "apple" },
  { id: "apple-m-32", label: "Apple M-series 32GB (unified)", vramGb: 32, unified: true, family: "apple" },
  { id: "apple-m-64", label: "Apple M-series 64GB (unified)", vramGb: 64, unified: true, family: "apple" },
  { id: "apple-m-128", label: "Apple M-series 128GB (unified)", vramGb: 128, unified: true, family: "apple" },
  { id: "cpu-ram-32", label: "CPU / 32GB system RAM", vramGb: 32, unified: true, family: "cpu" },
  { id: "cpu-ram-64", label: "CPU / 64GB system RAM", vramGb: 64, unified: true, family: "cpu" },
];

/**
 * @param {string} [id]
 * @returns {{ id: string; label: string; vramGb: number; unified?: boolean; family?: string } | null}
 */
export function gpuById(id = "") {
  const key = String(id || "").trim().toLowerCase();
  return gpuSpecs.find((gpu) => gpu.id === key) || null;
}

// --- Hardware intake (think-tank P0 #1: hardware-honest finder) -------------
// Free-form hardware descriptions the finder accepts, parsed into ONE explicit
// profile. There is deliberately NO default: a missing description resolves to
// null, never to a flagship GPU. Accepted forms:
//   preset ids        "laptop-8", "rtx3060-12", "apple-m-16", "cpu-ram-32", …
//   canonical aliases "8gb-laptop", "16gb-laptop", "cpu-only", "no-gpu"
//   free text         "8GB", "8", "8 gb laptop", "rtx3070-8", "rtx 3070 8gb",
//                     "mac 16gb", "apple 32", "cpu 8gb", "16gb ram"
// A bare number is treated as DEDICATED GPU memory unless the text (or the
// deviceFamily hint) says laptop / ram / cpu / apple, because the legacy `gpu`
// parameter name implies a GPU; the note records that assumption.
const HARDWARE_ALIASES = new Map([
  ["8gb-laptop", "laptop-8"], ["laptop-8gb", "laptop-8"], ["8gb laptop", "laptop-8"], ["laptop 8gb", "laptop-8"], ["laptop-8", "laptop-8"],
  ["16gb-laptop", "laptop-16"], ["laptop-16gb", "laptop-16"], ["16gb laptop", "laptop-16"], ["laptop 16gb", "laptop-16"], ["laptop-16", "laptop-16"],
]);
const CPU_ONLY_WORDS = new Set(["cpu", "cpu-only", "cpu_only", "cpuonly", "no-gpu", "no_gpu", "nogpu", "none", "integrated", "igpu", "ram-only"]);

export const supportedHardwareForms = Object.freeze([
  ...gpuSpecs.map((g) => g.id),
  "8gb-laptop", "16gb-laptop", "cpu-only", "no-gpu",
  "<N>gb (dedicated GPU memory)", "<N>gb laptop", "<N>gb ram", "apple <N>gb", "<gpu-name>-<N> (e.g. rtx3070-8)",
]);

function hardwareFamilyOf(text = "", hint = "") {
  const t = String(text || "").toLowerCase();
  const h = String(hint || "").toLowerCase();
  if (/\b(apple|mac|macbook|m1|m2|m3|m4|m5|unified|metal|mps)\b/.test(t) || h === "apple") return "apple";
  if (/\b(laptop|notebook|ram|cpu|system|no[- ]?gpu|integrated|igpu)\b/.test(t) || CPU_ONLY_WORDS.has(t) || h === "cpu") return "cpu";
  return "discrete";
}

function hardwareProfileFromSpec(spec, { raw, memoryOverrideGb = null } = {}) {
  const family = spec.family || "discrete";
  const memoryGb = Number(memoryOverrideGb) > 0 ? Number(memoryOverrideGb) : spec.vramGb;
  return finalizeHardwareProfile({
    raw, profile: spec.id, label: spec.label, gpuId: spec.id, deviceFamily: family, memoryGb,
    source: "preset", note: memoryOverrideGb ? `Preset ${spec.id} with customMemoryGb=${memoryGb} overriding its ${spec.vramGb} GB.` : null,
  });
}

function finalizeHardwareProfile(p) {
  const family = p.deviceFamily === "apple" ? "apple" : p.deviceFamily === "cpu" ? "cpu" : "discrete";
  const memoryKind = family === "apple" ? "unified" : family === "cpu" ? "ram" : "vram";
  const memoryGb = Number(p.memoryGb) > 0 ? round2(p.memoryGb) : null;
  const usable = memoryGb
    ? usableMemoryGb(family === "cpu" ? { systemRamGb: memoryGb, deviceFamily: "cpu" } : family === "apple" ? { unifiedGb: memoryGb, deviceFamily: "apple" } : { vramGb: memoryGb, deviceFamily: "nvidia" })
    : { usableGb: null, assumptions: ["No memory amount was given — capacity cannot be evaluated for this hardware."] };
  return {
    raw: p.raw ?? null,
    profile: p.profile,
    label: p.label,
    gpuId: p.gpuId || null,
    deviceFamily: family,
    memoryKind,
    memoryGb,
    usableGb: usable.usableGb,
    source: p.source,
    note: p.note || null,
    assumptions: usable.assumptions || [],
  };
}

export function parseHardware(raw = "", { customMemoryGb = 0, deviceFamily = "" } = {}) {
  const text = String(raw || "").trim().toLowerCase().replace(/\s+/g, " ");
  const custom = Number(customMemoryGb) > 0 ? Number(customMemoryGb) : 0;
  const hint = String(deviceFamily || "").trim().toLowerCase();
  const hintFamily = hint ? (["cpu", "no-gpu", "none", "integrated"].includes(hint) ? "cpu" : hint === "apple" ? "apple" : "discrete") : "";

  if (!text) {
    // No description: deviceFamily/customMemoryGb alone can still define a rig.
    if (custom > 0) {
      const family = hintFamily || "discrete";
      return finalizeHardwareProfile({
        raw: null, profile: `custom-${family}-${custom}`, label: `${custom} GB ${family === "cpu" ? "system RAM (no dedicated GPU)" : family === "apple" ? "Apple unified memory" : "dedicated GPU memory"}`,
        deviceFamily: family, memoryGb: custom, source: "deviceFamily+customMemoryGb",
        note: hintFamily ? null : "No device family given — customMemoryGb treated as dedicated GPU memory; pass deviceFamily=cpu for system RAM.",
      });
    }
    if (hintFamily === "cpu") {
      return finalizeHardwareProfile({ raw: null, profile: "cpu-only", label: "CPU-only (memory not stated)", deviceFamily: "cpu", memoryGb: null, source: "deviceFamily", note: "Add customMemoryGb (or hardware=8gb-laptop) so capacity can be evaluated." });
    }
    return null;
  }

  const alias = HARDWARE_ALIASES.get(text) || HARDWARE_ALIASES.get(text.replace(/[_ ]+/g, "-"));
  const preset = gpuById(alias || text);
  if (preset) return hardwareProfileFromSpec(preset, { raw, memoryOverrideGb: custom || null });

  if (CPU_ONLY_WORDS.has(text) || CPU_ONLY_WORDS.has(text.replace(/[_ ]+/g, "-"))) {
    if (custom > 0) {
      return finalizeHardwareProfile({ raw, profile: `cpu-${custom}`, label: `${custom} GB system RAM (no dedicated GPU)`, deviceFamily: "cpu", memoryGb: custom, source: "cpu-only+customMemoryGb" });
    }
    return finalizeHardwareProfile({ raw, profile: "cpu-only", label: "CPU-only (memory not stated)", deviceFamily: "cpu", memoryGb: null, source: "cpu-only", note: "Add customMemoryGb (or hardware=8gb-laptop) so capacity can be evaluated." });
  }

  // "<gpu-name>-<N>" / "<gpu-name> <N>gb": trailing number is the VRAM.
  const named = text.match(/^([a-z][a-z0-9 ]*?[a-z0-9])[ -]+(\d+(?:\.\d+)?)\s*(?:gb|gib|g)?$/);
  if (named && !/^\d/.test(named[1])) {
    const family = hardwareFamilyOf(named[1], hintFamily);
    const memoryGb = custom || Number(named[2]);
    const name = named[1].replace(/\s+/g, "-");
    return finalizeHardwareProfile({
      raw, profile: `${name}-${memoryGb}`, label: `${named[1]} ${memoryGb} GB`, deviceFamily: family, memoryGb, source: "free-form",
      note: family === "discrete" ? "Free-form GPU name: only the memory amount is used for capacity." : null,
    });
  }

  // "<N>gb", "<N>", "<N>gb laptop", "<N> gb ram", "laptop 8gb", "mac 16gb".
  const numeric = text.match(/(\d+(?:\.\d+)?)\s*(?:gb|gib|g)?\b/);
  if (numeric) {
    const words = text.replace(numeric[0], " ").trim();
    if (words && !/^[a-z -]*$/.test(words)) return null;
    const family = hardwareFamilyOf(words, hintFamily);
    const memoryGb = custom || Number(numeric[1]);
    if (!(memoryGb > 0) || memoryGb > 4096) return null;
    const profile = family === "cpu" ? `laptop-${memoryGb}gb-unified` : family === "apple" ? `apple-${memoryGb}gb-unified` : `gpu-${memoryGb}gb`;
    const label = family === "cpu" ? `${memoryGb} GB laptop / system RAM (no dedicated GPU)` : family === "apple" ? `Apple unified ${memoryGb} GB` : `${memoryGb} GB dedicated GPU memory`;
    return finalizeHardwareProfile({
      raw, profile, label, deviceFamily: family, memoryGb, source: "free-form",
      note: !words && !hintFamily ? "Bare number treated as dedicated GPU memory; say \"8gb laptop\" or pass deviceFamily=cpu for system RAM." : null,
    });
  }
  return null;
}

// Advisory fit vocabulary (think-tank P0 #1). This is the ONLY vocabulary the
// finder shows a human; it is advisory, never a verdict, and "unknown" is a
// first-class value. Mapped from usableFitVerdict's four-way capacity result.
export const FIT_TIERS = Object.freeze(["likely-fits", "tight", "likely-too-big", "unknown"]);
export function advisoryFitTier(capacityVerdict = "unknown") {
  switch (String(capacityVerdict || "")) {
    case "comfortable": return "likely-fits";
    case "tight": return "tight";
    case "offload-required": return "likely-too-big";
    case "incompatible": return "likely-too-big";
    default: return "unknown";
  }
}

// Bytes-per-weight for common precisions and GGUF/AWQ/GPTQ quantizations.
// GGUF K-quants store extra scale/min metadata, so effective bytes-per-weight
// is a bit above the nominal bit-width (e.g. Q4_K_M ≈ 4.58 bits ≈ 0.57 B).
const quantBytes = new Map([
  ["f32", 4],
  ["f16", 2],
  ["bf16", 2],
  ["int8", 1],
  ["q8_0", 1.06],
  ["q6_k", 0.82],
  ["q5_k_m", 0.69],
  ["q5_k_s", 0.67],
  ["q5_0", 0.66],
  ["q4_k_m", 0.57],
  ["q4_k_s", 0.55],
  ["q4_0", 0.56],
  ["q3_k_m", 0.44],
  ["q3_k_s", 0.40],
  ["q2_k", 0.33],
  ["awq", 0.55],
  ["gptq", 0.55],
  ["gptq-4bit", 0.55],
]);

// Normalize a quant/precision label to a canonical key in quantBytes.
export function normalizeQuant(quant = "") {
  const raw = String(quant || "").trim().toLowerCase().replace(/[\s]+/g, "");
  if (!raw) return null;
  if (raw === "fp32" || raw === "float32") return "f32";
  if (raw === "fp16" || raw === "float16") return "f16";
  if (raw === "bfloat16") return "bf16";
  if (raw === "int8" || raw === "q8" || raw === "8bit") return raw === "q8" ? "q8_0" : "int8";
  if (raw === "q4" || raw === "4bit") return "q4_k_m";
  if (raw === "q5") return "q5_k_m";
  if (raw === "q6") return "q6_k";
  if (raw === "q3") return "q3_k_m";
  if (raw === "q2") return "q2_k";
  if (raw.includes("awq")) return "awq";
  if (raw.includes("gptq")) return "gptq";
  if (quantBytes.has(raw)) return raw;
  return null;
}

// bytes/param for a quant label. Defaults to F16 (2) when unrecognized —
// the common "just weights, half precision" assumption.
export function bytesPerParam(quant = "f16") {
  const key = normalizeQuant(quant);
  if (key && quantBytes.has(key)) return quantBytes.get(key);
  return 2;
}

// Infer a quant label from a filename like "model-Q4_K_M.gguf". Returns a
// canonical quant key or null when nothing recognizable is present.
// Shared with the catalog's SQL download-size projection.
export const DETECT_QUANT_PATTERNS = Object.freeze([
  "q4_k_m", "q4_k_s", "q5_k_m", "q5_k_s", "q3_k_m", "q3_k_s",
  "q8_0", "q6_k", "q5_0", "q4_0", "q2_k",
  "iq4_xs", "iq3_xs", "iq2_xs",
  "bf16", "f16", "f32", "int8", "awq", "gptq",
]);
export function detectQuant(filePath = "") {
  const name = String(filePath || "").toLowerCase();
  // Ordered longest-first so Q4_K_M wins over Q4_0/Q4.
  for (const pat of DETECT_QUANT_PATTERNS) {
    const re = new RegExp(`(?:^|[^a-z0-9])${pat.replace(/_/g, "_")}(?:$|[^a-z0-9])`);
    if (re.test(name)) {
      if (pat.startsWith("iq4")) return "q4_k_s";
      if (pat.startsWith("iq3")) return "q3_k_s";
      if (pat.startsWith("iq2")) return "q2_k";
      return pat;
    }
  }
  return null;
}

// Extract a parameter count from a model name / tag string.
// Handles "7b", "1.5B", "70b", and MoE "8x7b" (N experts × M params each).
// Returns { totalB, activeB } in billions, or null when nothing is found.
//   - MoE total is approximated as N×M (an upper bound; shared attention makes
//     the real total a little lower).
//   - MoE active params use a top-2 routing heuristic: activeB ≈ 2×M, capped
//     at totalB. This mirrors Mixtral-style 8x7b (~13B active) closely enough
//     for capacity planning; note weights still need totalB of memory resident.
// Tier 0.1 (breakout spec): ONE evidence-tiered weight-size resolver so an
// unknown fit can never become a positive fit anywhere. Evidence tiers:
//   exact-selected-file  — a concrete single-file representation (e.g. one
//                          GGUF) with a real byte size;
//   exact-weight-set     — complete file inventory, all weight files sized;
//   parameter-derived    — params parsed from the name/tags (MoE: TOTAL
//                          params determine resident capacity; active params
//                          affect compute only);
//   unknown              — no trustworthy size evidence. FAILS CLOSED.
// A partial hosted subset (support files, a lone tokenizer) must NEVER be
// treated as the model footprint, and artifact.sizeBytes is only trusted when
// the inventory is complete.
// Weight VARIANTS (think-tank P0 #1). A repo that ships several quantizations
// (Q2_K … Q8_0 GGUFs, or an AWQ dir beside fp16 safetensors) holds N alternative
// copies of the SAME model; the user downloads ONE of them. The old estimator
// summed every weight file in the repo into one "memory needed" number, so a 3B
// Q4 model "needed ~63 GB". This groups files into standalone variants:
//   - each unsharded .gguf is its own complete variant;
//   - sharded GGUFs (-00001-of-00003.gguf) form one variant, complete only when
//     every shard is listed;
//   - non-GGUF weight files (safetensors/bin/pt shards) form ONE full-precision
//     set, complete only when the inventory is complete.
// Bytes are NEVER summed across variants.
const WEIGHT_FILE_RE = /\.(safetensors|gguf|bin|pt|pth|onnx)$/i;
// Shard suffixes are usually 5 digits but real uploads vary (canary: -0001-of-00010).
const GGUF_SHARD_RE = /-(\d{2,6})-of-(\d{2,6})\.gguf$/i;
// Size SOURCE for the whole capacity/fit path. storageSizeBytes is the real
// mirrored/hosted object size (postgres-control-plane sets it from the actual
// bytes); sizeBytes can be a stale/declared upstream value. Every other size
// reader (effectiveFileSizeBytes, guided-download-card, live-download-
// verification, downloadsRowBytes) treats storageSizeBytes as authoritative with
// sizeBytes as fallback — so fit must too, or a re-quant/recompression sizes the
// model against the wrong bytes and returns a wrong likely-fits/tight/too-big
// verdict. Authoritative-first, then declared fallback, then unknown (0).
const fileBytes = (f) => Number(f?.storageSizeBytes || f?.sizeBytes || 0);

// Ordered preference when no hardware budget is known: the conventional
// default quant first, then the next-most-common, else the smallest variant.
export const NO_BUDGET_QUANT_PREFERENCE = Object.freeze(["q4_k_m", "q4_k_s", "q4_0", "q5_k_m", "q3_k_m"]);

export function weightVariants(files = [], { fullyListed = false } = {}) {
  const listed = (Array.isArray(files) ? files : []).filter((f) => WEIGHT_FILE_RE.test(String(f?.path || "")) && fileBytes(f) > 0);
  const groups = new Map();
  for (const f of listed) {
    const path = String(f.path || "");
    const isGguf = /\.gguf$/i.test(path);
    const shard = path.match(GGUF_SHARD_RE);
    const key = isGguf ? (shard ? path.replace(GGUF_SHARD_RE, ".gguf") : path) : "__weight-set__";
    if (!groups.has(key)) groups.set(key, { key, kind: isGguf ? (shard ? "gguf-sharded" : "gguf") : "weight-set", files: [], expectedShards: shard ? Number(shard[2]) : null });
    groups.get(key).files.push(f);
  }
  return [...groups.values()].map((g) => {
    const sizeBytes = g.files.reduce((sum, f) => sum + fileBytes(f), 0);
    const primary = g.files[0];
    // An unsharded GGUF is complete by itself (its bytes are that one file's
    // real size). A sharded GGUF or a safetensors/bin set is only trusted from
    // a complete inventory — a partial listing cannot vouch for a multi-file
    // footprint (the giant-repo canary: never size a repo from a subset).
    const complete = g.kind === "gguf" ? true
      : g.kind === "gguf-sharded" ? (fullyListed && new Set(g.files.map((f) => String(f.path))).size === g.expectedShards)
        : fullyListed;
    const quant = detectQuant(g.kind === "weight-set" ? g.files.map((f) => String(f.path)).join(" ") : g.key)
      || (g.kind === "weight-set" ? "f16" : null);
    return {
      path: g.kind === "weight-set" ? (g.files.length === 1 ? String(primary.path) : `${g.files.length} weight files`) : g.key,
      kind: g.kind,
      quant,
      sizeBytes,
      sizeGb: round2(sizeBytes / 1e9),
      fileCount: g.files.length,
      complete,
      sha256: g.files.length === 1 ? (primary.sha256 || null) : null,
    };
  }).sort((a, b) => a.sizeBytes - b.sizeBytes);
}

// Pick the variant to size AGAINST for the asker's hardware. `totalGbFor(v)`
// is the full run footprint (weights + KV cache + overhead) of a variant, so
// the choice accounts for context length, not just file size:
//   1. the largest complete variant whose footprint stays ≤ 85% of usable
//      memory (a comfortable-to-tight landing, the quality-maximizing pick);
//   2. else the largest that fits at all (≤ usable);
//   3. else the smallest complete variant, flagged as over budget.
// With no budget, the conventional q4_k_m-first preference applies.
export function selectWeightVariant(variants = [], { budgetBytes = null, totalBytesFor = (v) => v.sizeBytes } = {}) {
  const complete = (variants || []).filter((v) => v.complete && v.sizeBytes > 0);
  if (!complete.length) return { variant: null, basis: "no-complete-variant" };
  if (complete.length === 1) return { variant: complete[0], basis: "only-variant" };
  const budget = Number(budgetBytes) > 0 ? Number(budgetBytes) : 0;
  if (budget > 0) {
    const footprint = (v) => Number(totalBytesFor(v)) || v.sizeBytes;
    const comfortable = complete.filter((v) => footprint(v) <= budget * 0.85);
    if (comfortable.length) return { variant: comfortable[comfortable.length - 1], basis: "largest-variant-within-budget" };
    const fitting = complete.filter((v) => footprint(v) <= budget);
    if (fitting.length) return { variant: fitting[fitting.length - 1], basis: "largest-variant-that-fits" };
    return { variant: complete[0], basis: "smallest-variant-over-budget" };
  }
  for (const q of NO_BUDGET_QUANT_PREFERENCE) {
    const hit = complete.find((v) => v.quant === q);
    if (hit) return { variant: hit, basis: `preferred-quant-${q}-no-hardware` };
  }
  return { variant: complete[0], basis: "smallest-variant-no-hardware" };
}

export function deriveWeightEvidence({ name = "", tags = [], files = [], fileCount = 0, sizeBytes = 0, inventoryComplete = false, selectedFile = null, budgetBytes = null, ctx = 8192 } = {}) {
  const assumptions = [];
  const listed = Array.isArray(files) ? files : [];
  const weightFiles = listed.filter((f) => WEIGHT_FILE_RE.test(String(f?.path || "")) && fileBytes(f) > 0);
  const params = parseParamCount(`${name} ${(tags || []).join(" ")}`);
  // Provably partial (declared count exceeds listing) => refuse to sum a set.
  // Uncounted (fileCount absent) => the caller's list IS the inventory.
  const declared = Number(fileCount) || 0;
  const fullyListed = inventoryComplete || (listed.length > 0 && listed.length >= declared);
  const variants = weightVariants(listed, { fullyListed });
  const variantSummary = variants.slice(0, 24).map(({ path, quant, sizeBytes: bytes, sizeGb, fileCount: n, complete, kind }) => ({ path, quant, sizeBytes: bytes, sizeGb, fileCount: n, complete, kind }));

  // Tier 1: exact selected single-file representation (caller-chosen file).
  const chosenBytes = selectedFile ? fileBytes(selectedFile) : 0;
  if (selectedFile && chosenBytes > 0) {
    const chosenPath = String(selectedFile.path || "");
    return {
      paramsTotalB: params?.totalB ?? null,
      paramsActiveB: params?.activeB ?? null,
      weightBytes: chosenBytes,
      evidence: "exact-selected-file",
      recommendedFile: { path: chosenPath, quant: detectQuant(chosenPath), sizeBytes: chosenBytes, sizeGb: round2(chosenBytes / 1e9), sha256: selectedFile.sha256 || null, basis: "caller-selected" },
      variants: variantSummary,
      assumptions: [`Weights = the selected file ${chosenPath.split("/").pop()} (${round2(chosenBytes / 1e9)} GB actual bytes).`],
    };
  }

  // Tier 1b/2: a complete variant sized from real bytes. Several variants =>
  // size the ONE the asker would download; never the sum of all of them.
  // Footprint per variant = its real weight bytes + KV cache at `ctx` + runtime
  // overhead, so the pick already accounts for the context the asker needs.
  const totalBytesFor = (v) => estimateFit({ paramsB: params?.totalB ?? null, quant: v.quant || "f16", fileSizeBytes: v.sizeBytes, ctx }).totalGb * 1e9;
  const { variant, basis } = selectWeightVariant(variants, { budgetBytes, totalBytesFor });
  if (variant && variant.sizeBytes > 1_000_000) {
    const single = variant.kind !== "weight-set";
    const recommendedFile = { path: variant.path, quant: variant.quant, sizeBytes: variant.sizeBytes, sizeGb: variant.sizeGb, fileCount: variant.fileCount, sha256: variant.sha256, basis };
    if (variants.length > 1) {
      assumptions.push(`${variants.length} weight variants in this repo; sized against ${variant.path} (${variant.sizeGb} GB) only — variants are alternatives, never summed.`);
      if (basis === "smallest-variant-over-budget") assumptions.push("Even the smallest complete variant exceeds the weight budget for this hardware.");
    }
    return {
      paramsTotalB: params?.totalB ?? null,
      paramsActiveB: params?.activeB ?? null,
      weightBytes: variant.sizeBytes,
      evidence: single ? "exact-selected-file" : "exact-weight-set",
      recommendedFile,
      variants: variantSummary,
      assumptions: [
        ...assumptions,
        single
          ? `Weights = the selected file ${String(variant.path).split("/").pop()} (${variant.sizeGb} GB actual bytes).`
          : `Weights = sum of ${variant.fileCount} weight file(s) from a complete inventory.`,
      ],
    };
  }
  if (!fullyListed && weightFiles.length > 0) {
    assumptions.push("File inventory is partial — listed weight bytes were NOT used (a partial subset must not define the model footprint).");
  }

  // Tier 3: parameter-derived (name/tags). MoE totals count for capacity.
  const parsed = parseParamCount(`${name} ${(tags || []).join(" ")}`);
  if (parsed?.totalB) {
    if (parsed.activeB && parsed.activeB !== parsed.totalB) {
      assumptions.push(`MoE: ${parsed.totalB}B total resident weights determine memory capacity; ~${parsed.activeB}B active affects speed, not storage.`);
    }
    return { paramsTotalB: parsed.totalB, paramsActiveB: parsed.activeB ?? null, weightBytes: null, evidence: "parameter-derived", recommendedFile: null, variants: variantSummary, assumptions: [...assumptions, "Size derived from the parameter count in the name — approximate."] };
  }

  // Unknown: fail closed. sizeBytes without a complete inventory is untrusted.
  if (Number(sizeBytes) > 0 && !fullyListed) {
    assumptions.push("artifact.sizeBytes exists but the inventory is incomplete — not trusted as the runnable footprint.");
  }
  return { paramsTotalB: null, paramsActiveB: null, weightBytes: null, evidence: "unknown", recommendedFile: null, variants: variantSummary, assumptions: [...assumptions, "No trustworthy size evidence — fit is UNKNOWN and never counts as a positive fit."] };
}

export function parseParamCount(nameOrTags = "") {
  const text = Array.isArray(nameOrTags) ? nameOrTags.join(" ") : String(nameOrTags || "");
  const lower = text.toLowerCase();
  // MoE form: "8x7b", "8 x 7 b"
  const moe = lower.match(/(\d+)\s*x\s*([\d.]+)\s*b\b/);
  if (moe) {
    const experts = Number(moe[1]);
    const each = Number(moe[2]);
    if (experts > 0 && each > 0) {
      const totalB = round2(experts * each);
      const activeB = round2(Math.min(totalB, 2 * each));
      return { totalB, activeB };
    }
  }
  // Plain form: "7b", "1.5B", "70 b". Avoid matching things like "4bit".
  const dense = lower.match(/([\d.]+)\s*b\b(?!it)/);
  if (dense) {
    const n = Number(dense[1]);
    if (n > 0 && n < 100000) {
      const totalB = round2(n);
      return { totalB, activeB: totalB };
    }
  }
  return null;
}

// Layer/head defaults keyed off dense parameter count, used when the model's
// config.json isn't available. Values track typical modern decoder-only LLMs:
// headDim ≈ 128 and GQA with ~8 KV heads are near-universal for >=7B models.
function archDefaults(paramsB = 7) {
  const p = Number(paramsB) || 7;
  let nLayers;
  if (p < 1.5) nLayers = 22;
  else if (p < 4) nLayers = 28;
  else if (p < 9) nLayers = 32;
  else if (p < 16) nLayers = 40;
  else if (p < 35) nLayers = 48;
  else if (p < 50) nLayers = 60;
  else if (p < 90) nLayers = 80;
  else nLayers = 96;
  // Tiny models often predate GQA and use more KV heads; big ones use GQA.
  const nKvHeads = p < 3 ? 16 : 8;
  const headDim = 128;
  return { nLayers, nKvHeads, headDim };
}

// Core capacity estimate. All sizes returned in GB (1e9 bytes).
//   weights = fileSizeBytes when given, else paramsB × bytesPerParam(quant).
//   KV cache (fp16) = 2 (K+V) × nLayers × nKvHeads × headDim × ctx × batch × 2B.
//   overhead ≈ max(0.8 GB, 8% of weights) for activations, CUDA/runtime, frag.
export function estimateFit({
  paramsB = null,
  quant = "f16",
  fileSizeBytes = null,
  ctx = 8192,
  batch = 1,
  nLayers = null,
  nKvHeads = null,
  headDim = null,
} = {}) {
  const defaults = archDefaults(paramsB ?? 7);
  const layers = Number(nLayers) || defaults.nLayers;
  const kvHeads = Number(nKvHeads) || defaults.nKvHeads;
  const dim = Number(headDim) || defaults.headDim;

  const weightsBytes = fileSizeBytes && fileSizeBytes > 0
    ? Number(fileSizeBytes)
    : (Number(paramsB) || 0) * 1e9 * bytesPerParam(quant);

  const kvBytes = 2 * layers * kvHeads * dim * (Number(ctx) || 0) * (Number(batch) || 1) * 2;

  const weightsGb = weightsBytes / 1e9;
  const kvGb = kvBytes / 1e9;
  const overheadGb = Math.max(0.8, weightsGb * 0.08);
  const totalGb = weightsGb + kvGb + overheadGb;

  return {
    weightsGb: round2(weightsGb),
    kvGb: round2(kvGb),
    overheadGb: round2(overheadGb),
    totalGb: round2(totalGb),
  };
}

// Verdict for a total footprint against a GPU. "tight" means it fits but lands
// within the top 10% of memory (little room for fragmentation/growth).
export function fitVerdict(totalGb, gpu) {
  const vram = typeof gpu === "number" ? gpu : Number(gpu?.vramGb) || 0;
  const headroomGb = round2(vram - totalGb);
  let verdict;
  if (totalGb <= vram * 0.9) verdict = "fits";
  else if (totalGb <= vram) verdict = "tight";
  else verdict = "no";
  return { verdict, headroomGb };
}

// Quant menu used for "what if this file were …" rows, small→large.
const whatIfQuants = ["q2_k", "q3_k_m", "q4_k_m", "q5_k_m", "q6_k", "q8_0", "f16"];

// Largest context (in tokens) that still fits/tights on `gpu`, via binary
// search over a stepped range. Weights are held fixed; only KV grows with ctx.
function maxCtxThatFits({ paramsB, quant, fileSizeBytes, batch, gpu }) {
  const step = 256;
  let lo = 0;
  let hi = 1_048_576; // 1M tokens ceiling
  const fitsAt = (ctx) => {
    if (ctx <= 0) return true;
    const est = estimateFit({ paramsB, quant, fileSizeBytes, ctx, batch });
    return fitVerdict(est.totalGb, gpu).verdict !== "no";
  };
  if (!fitsAt(step)) return 0; // weights alone already overflow
  while (hi - lo > step) {
    const mid = Math.floor((lo + hi) / 2 / step) * step;
    if (fitsAt(mid)) lo = mid;
    else hi = mid;
  }
  return lo;
}

// Top-level convenience: take an artifact-shaped object and produce a full
// per-GPU + per-quant capacity report. Deterministic and pure.
//   artifactLike: { name, tags?, sizeBytes?, files?: [{ path, sizeBytes }] }
//   opts: { gpu (preset id or free-form hardware; NO default — null target
//          means no per-target verdict, never a substituted flagship GPU),
//          ctx=8192, batch=1 }
export function fitReport(artifactLike = {}, { gpu = null, ctx = 8192, batch = 1 } = {}) {
  const files = artifactLike.files || [];
  const parsedTarget = gpu ? parseHardware(gpu) : null;
  const targetGpu = parsedTarget && parsedTarget.memoryGb
    ? { id: parsedTarget.gpuId || parsedTarget.profile, label: parsedTarget.label, vramGb: parsedTarget.memoryGb, usableGb: parsedTarget.usableGb, family: parsedTarget.deviceFamily }
    : null;
  const nameAndTags = `${artifactLike.name || ""} ${(artifactLike.tags || []).join(" ")}`;
  const params = parseParamCount(nameAndTags);
  const paramsB = params?.totalB ?? null;

  // Tier 0.1: weights come from the evidence resolver — the ONE variant the
  // asker would download for this hardware (real bytes), a complete weight
  // set, or params. NEVER a partial subset, a bare artifact.sizeBytes with an
  // incomplete inventory (fail closed instead), or the sum of alternative
  // quantizations.
  const evidence = deriveWeightEvidence({
    name: nameAndTags,
    files,
    fileCount: Number(artifactLike.fileCount || 0),
    sizeBytes: Number(artifactLike.sizeBytes || 0),
    budgetBytes: targetGpu?.usableGb ? targetGpu.usableGb * 1e9 : null,
    ctx,
  });
  // `weightFile` keeps its historical meaning: the chosen .gguf, or null.
  const weightFile = evidence.recommendedFile && /\.gguf$/i.test(String(evidence.recommendedFile.path || ""))
    ? evidence.recommendedFile
    : null;
  // Fail closed on unknown evidence. With no trustworthy bytes and no parameter
  // count, weights would compute as 0 GB and every rig would read "fits". The
  // largest LISTED weight file is a safe LOWER BOUND on the footprint: it can
  // justify a negative verdict ("no") but never a positive one, so anything
  // that is not "no" degrades to "unknown" in that state.
  const weightsKnown = Boolean(evidence.weightBytes) || Boolean(paramsB);
  const listedWeightMaxBytes = files.reduce((max, f) => (WEIGHT_FILE_RE.test(String(f?.path || "")) ? Math.max(max, fileBytes(f)) : max), 0);
  const lowerBoundBytes = !weightsKnown && listedWeightMaxBytes > 0 ? listedWeightMaxBytes : null;
  const fileSizeBytes = evidence.weightBytes || lowerBoundBytes || null;
  const guard = (verdict) => (weightsKnown ? verdict : verdict === "no" ? "no" : "unknown");

  // Quant: from the chosen file, else from name/tags, else assume F16
  // (typical safetensors half-precision upload).
  const quant = evidence.recommendedFile?.quant
    || detectQuant(weightFile?.path || "")
    || detectQuant(nameAndTags)
    || "f16";

  const base = estimateFit({ paramsB, quant, fileSizeBytes, ctx, batch });

  const gpus = gpuSpecs.map((spec) => {
    const est = estimateFit({ paramsB, quant, fileSizeBytes, ctx, batch });
    const { verdict, headroomGb } = fitVerdict(est.totalGb, spec);
    return { id: spec.id, label: spec.label, vramGb: spec.vramGb, unified: !!spec.unified, verdict: guard(verdict), headroomGb, totalGb: est.totalGb };
  });

  // No target hardware => no target verdict. Never substitute a flagship GPU.
  const maxCtx = targetGpu ? maxCtxThatFits({ paramsB, quant, fileSizeBytes, batch, gpu: targetGpu }) : null;

  // What-if: recompute weights from paramsB at each quant. Skipped when the
  // parameter count is unknown (no basis to re-derive weight size). Verdicts
  // are null without a target.
  const whatIf = paramsB
    ? whatIfQuants.map((q) => {
        const est = estimateFit({ paramsB, quant: q, fileSizeBytes: null, ctx, batch });
        const { verdict, headroomGb } = targetGpu ? fitVerdict(est.totalGb, targetGpu) : { verdict: null, headroomGb: null };
        return { quant: q, bytesPerParam: bytesPerParam(q), weightsGb: est.weightsGb, totalGb: est.totalGb, verdict: verdict ? guard(verdict) : null, headroomGb };
      })
    : [];

  return {
    name: artifactLike.name || "",
    paramsB,
    activeB: params?.activeB ?? null,
    quant,
    weightFile: weightFile?.path || null,
    fileSizeBytes,
    weightsEvidence: evidence.evidence,
    weightsKnown,
    // True when the footprint is only a lower bound from a partial listing:
    // negative verdicts are honest, positive ones are withheld as "unknown".
    weightsLowerBound: Boolean(lowerBoundBytes),
    recommendedFile: evidence.recommendedFile || null,
    variants: evidence.variants || [],
    ctx,
    batch,
    estimate: base,
    gpus,
    target: targetGpu
      ? { id: targetGpu.id, label: targetGpu.label, vramGb: targetGpu.vramGb, usableGb: targetGpu.usableGb, maxCtx }
      : null,
    targetReason: targetGpu ? null : (gpu ? "hardware-unrecognized" : "no-hardware-specified"),
    whatIf,
  };
}

// --- Wave 1: KV-cache-aware memory model + unified-memory usable capacity ----
// These are additive to the exports above; nothing here changes the signatures
// server.mjs already imports (fitReport / estimateFit / gpuSpecs / …). They power
// the hardware-first Model Finder: an explicit weights + KV + overhead breakdown,
// an Apple-unified/discrete/CPU "usable memory" model, and a capacity verdict.
//
// NOTE ON NAMING: the spec calls the new capacity verdict "fitVerdict(total,
// usable)", but this module already exports a `fitVerdict(total, gpu)` that
// server.mjs' report path depends on (verdicts "fits"/"tight"/"no"). To keep
// every existing export working we expose the new four-way verdict as
// `usableFitVerdict` instead of overloading the old name.

// bytes-per-element for a KV cache stored at a given bit-width (fp16 = 2 bytes).
function kvBytesPerElement(kvCacheBits = 16) {
  const bits = Number(kvCacheBits) > 0 ? Number(kvCacheBits) : 16;
  return bits / 8;
}

// KV-cache-aware run-memory estimate. Explicitly split into weights, KV cache,
// and runtime overhead, each in GB (1e9 bytes), plus a plain-language list of
// every assumption that fed the number so the UI can be honest about them.
//
//   weightGb   = paramsB × (quantBitsPerWeight / 8)
//   kvCacheGb  = 2 (K+V) × layers × kvHeads × headDim × contextTokens × batch
//                × (kvCacheBits / 8)
//   overheadGb = max(0.8 GB, runtimeOverheadFactor × weightGb)
//
// When layers / kvHeads / headDim are unknown they are derived from paramsB via
// archDefaults() and the derivation is recorded in `assumptions`.
export function estimateRunMemory({
  paramsB = null,
  quantBitsPerWeight = null,
  layers = null,
  kvHeads = null,
  headDim = null,
  contextTokens = 0,
  batch = 1,
  kvCacheBits = 16,
  runtimeOverheadFactor = 0.08,
} = {}) {
  const assumptions = [];

  const p = Number(paramsB) > 0 ? Number(paramsB) : 0;
  if (!(Number(paramsB) > 0)) {
    assumptions.push("paramsB missing/invalid → weights treated as 0 GB (supply paramsB or fileSize for a real figure).");
  }

  let bitsPerWeight = Number(quantBitsPerWeight);
  if (!(bitsPerWeight > 0)) {
    bitsPerWeight = 16;
    assumptions.push("quantBitsPerWeight unknown → assumed 16-bit (fp16) weights.");
  }

  const defaults = archDefaults(p || 7);
  let nLayers = Number(layers);
  if (!(nLayers > 0)) {
    nLayers = defaults.nLayers;
    assumptions.push(`layers unknown → derived ${nLayers} from ${p || 7}B (conservative decoder-only heuristic).`);
  }
  let nKvHeads = Number(kvHeads);
  if (!(nKvHeads > 0)) {
    nKvHeads = defaults.nKvHeads;
    assumptions.push(`kvHeads unknown → assumed ${nKvHeads} (GQA-style; smaller pre-GQA models use more).`);
  }
  let dim = Number(headDim);
  if (!(dim > 0)) {
    dim = defaults.headDim;
    assumptions.push(`headDim unknown → assumed ${dim} (near-universal for modern LLMs).`);
  }

  const ctx = Math.max(0, Number(contextTokens) || 0);
  const b = Math.max(1, Number(batch) || 1);
  const kvBpe = kvBytesPerElement(kvCacheBits);
  if (Number(kvCacheBits) > 0 && Number(kvCacheBits) !== 16) {
    assumptions.push(`KV cache stored at ${Number(kvCacheBits)}-bit (${kvBpe} bytes/element).`);
  }

  const weightBytes = p * 1e9 * (bitsPerWeight / 8);
  const kvBytes = 2 * nLayers * nKvHeads * dim * ctx * b * kvBpe;

  const weightGb = weightBytes / 1e9;
  const kvCacheGb = kvBytes / 1e9;
  const factor = Number(runtimeOverheadFactor) >= 0 ? Number(runtimeOverheadFactor) : 0.08;
  const overheadGb = Math.max(0.8, weightGb * factor);
  assumptions.push(`overhead = max(0.8 GB, ${Math.round(factor * 100)}% of weights) for activations, runtime, and fragmentation.`);

  const totalGb = weightGb + kvCacheGb + overheadGb;

  return {
    weightGb: round2(weightGb),
    kvCacheGb: round2(kvCacheGb),
    overheadGb: round2(overheadGb),
    totalGb: round2(totalGb),
    // False when paramsB was missing: the total is then KV+overhead only and
    // must never feed a positive capacity verdict.
    weightsKnown: p > 0,
    assumptions,
  };
}

// Normalize a device-family label to one of: "apple" | "cpu" | "discrete".
function normalizeDeviceFamily(deviceFamily = "") {
  const raw = String(deviceFamily || "").trim().toLowerCase();
  if (!raw) return "discrete";
  if (raw.includes("apple") || raw === "mps" || raw === "metal" || raw.includes("m-series") || raw.includes("unified")) return "apple";
  if (raw.includes("cpu") || raw === "none" || raw.includes("ram-only")) return "cpu";
  // nvidia / amd / intel / cuda / rocm / any discrete accelerator.
  return "discrete";
}

// How much of a device's memory is actually usable to hold weights + KV + runtime.
// Accepts arbitrary custom numbers (not just preset rigs):
//   - Apple Silicon (unified): min(unifiedGb × 0.75, unifiedGb − 4). macOS keeps a
//     few GB for the OS and caps the GPU working-set well under the full pool.
//   - Discrete GPU: vramGb minus a 0.6–1.0 GB runtime/context reserve.
//   - CPU-only: systemRamGb × 0.6 (OS + page cache + inference scratch overhead).
// Returns { usableGb, deviceFamily, assumptions: [] }.
export function usableMemoryGb({
  vramGb = null,
  unifiedGb = null,
  systemRamGb = null,
  deviceFamily = "",
} = {}) {
  const family = normalizeDeviceFamily(deviceFamily);
  const assumptions = [];

  if (family === "apple") {
    const pool = Number(unifiedGb) > 0 ? Number(unifiedGb) : (Number(systemRamGb) > 0 ? Number(systemRamGb) : 0);
    const usable = Math.max(0, Math.min(pool * 0.75, pool - 4));
    assumptions.push("Apple unified memory: usable ≈ min(75% of unified, unified − 4 GB) for macOS reserve + GPU working-set cap.");
    return { usableGb: round2(usable), deviceFamily: family, assumptions };
  }

  if (family === "cpu") {
    const ram = Number(systemRamGb) > 0 ? Number(systemRamGb) : (Number(unifiedGb) > 0 ? Number(unifiedGb) : 0);
    const usable = Math.max(0, ram * 0.6);
    assumptions.push("CPU-only: usable ≈ 60% of system RAM (OS, page cache, and inference scratch consume the rest).");
    return { usableGb: round2(usable), deviceFamily: family, assumptions };
  }

  // Discrete accelerator.
  const vram = Number(vramGb) > 0 ? Number(vramGb) : (Number(unifiedGb) > 0 ? Number(unifiedGb) : 0);
  // Reserve scales with card size but is clamped to the documented 0.6–1.0 GB band.
  const reserve = vram > 0 ? Math.min(1.0, Math.max(0.6, vram * 0.02)) : 0;
  const usable = Math.max(0, vram - reserve);
  assumptions.push(`Discrete GPU: usable = VRAM − ${round2(reserve)} GB runtime/context reserve.`);
  return { usableGb: round2(usable), deviceFamily: family, assumptions };
}

// Four-way capacity verdict against a usable-memory budget (see naming note above).
//   comfortable      total ≤ 75% of usable
//   tight            total ≤ 95% of usable
//   offload-required total ≤ 1.6× usable (fits only by spilling to CPU/disk)
//   incompatible     otherwise (or no usable memory at all)
// headroomGb is usable − total (negative when over budget).
export function usableFitVerdict(totalGb, usableGb, { weightsKnown = true } = {}) {
  // Fail closed on missing weight evidence: a total built from unknown weights
  // (KV + overhead only) is ~2 GB for any model and would read "comfortable".
  // Unknown evidence is never a positive verdict.
  if (!weightsKnown || !(Number(totalGb) > 0)) {
    return { verdict: "unknown", headroomGb: null };
  }
  const total = Number(totalGb) || 0;
  const usable = Number(usableGb) || 0;
  const headroomGb = round2(usable - total);
  let verdict;
  if (usable <= 0) verdict = "incompatible";
  else if (total <= usable * 0.75) verdict = "comfortable";
  else if (total <= usable * 0.95) verdict = "tight";
  else if (total <= usable * 1.6) verdict = "offload-required";
  else verdict = "incompatible";
  return { verdict, headroomGb };
}

function round2(n) {
  return Math.round((Number(n) || 0) * 100) / 100;
}

// Labels and selection policy for model weight files (pickle-family vs safetensors/GGUF).

const PICKLE_EXECUTABLE_SUFFIX = /\.(bin|pt|pth|pkl|pickle|ckpt|joblib|dill)(?:\.|$)/i;

const SAFE_PREFERRED_SUFFIX = /\.(safetensors|gguf)(?:\.|$)/i;

export function isPickleExecutableWeightPath(path = "") {
  return PICKLE_EXECUTABLE_SUFFIX.test(String(path));
}

export function isSafetensorsOrGgufPath(path = "") {
  return SAFE_PREFERRED_SUFFIX.test(String(path));
}

/** Machine- and human-readable label for a hosted weight path. */
export function weightFormatSafetyForPath(path = "") {
  const name = String(path || "");
  if (isSafetensorsOrGgufPath(name)) {
    return Object.freeze({
      path: name,
      container: name.toLowerCase().endsWith(".gguf") ? "gguf" : "safetensors",
      executesCodeOnLoad: false,
      beginnerSafe: true,
      agentLabel: "Non-executing weight container (safetensors or GGUF).",
    });
  }
  if (isPickleExecutableWeightPath(name)) {
    return Object.freeze({
      path: name,
      container: "pickle-family",
      executesCodeOnLoad: true,
      beginnerSafe: false,
      agentLabel: "Pickle-family weight: loading can execute code. Prefer safetensors or GGUF when both exist.",
    });
  }
  return Object.freeze({
    path: name,
    container: "other",
    executesCodeOnLoad: null,
    beginnerSafe: null,
    agentLabel: null,
  });
}

/** Prefer safetensors/GGUF over pickle-family when ranking default downloads. */
export function weightFormatSafetyRankPenalty(path = "") {
  if (isPickleExecutableWeightPath(path)) return 20;
  if (isSafetensorsOrGgufPath(path)) return 0;
  return 5;
}

export function annotateFileWeightSafety(file = {}) {
  const path = file.path || file.filePath || file.name || "";
  const safety = weightFormatSafetyForPath(path);
  if (!safety.agentLabel) return file;
  return { ...file, weightSafety: safety };
}

/** Drop pickle-family weights from beginner-oriented finder picks. */
export function excludePickleWeightsForBeginner(file = {}) {
  const path = file.path || file.filename || "";
  return !isPickleExecutableWeightPath(path);
}

import type { MachineProbe } from '../lib/tauri';
import proof from './starter-proof.json';

// Locked after the public 20-prompt novice eval. The exact weights and embedded
// template were also exercised locally. See docs/starter-model-20261019.
export const STARTER = {
  id: 'hf-model-lmstudio-community-qwen3-0-6b-gguf',
  repo: 'lmstudio-community/Qwen3-0.6B-GGUF',
  file: 'Qwen3-0.6B-Q4_K_M.gguf',
  sha256: 'cd47557a67d7e8f2891d98b5e1dbf2988544569fdf4f1bdb30e92b71aa61b548',
  templateSha256: '3aac5ae38213274995d5397b312902a368fe2c240b223d3573f076ad64d96ad7',
  size: 484219808,
  label: 'Qwen 3',
  systemPrompt: '/no_think',
};

/** Pinned GGUF fallback and catalog identity. The native automatic chooser can
 * select its separately qualified MLX snapshot after these checks. Unmeasured
 * hardware keeps this GGUF profile. More RAM does not shorten a download. */
export function starterForMachine(machine: MachineProbe): typeof STARTER | null {
  // sysinfo reports usable physical RAM on some PCs. Match the probe's nearest
  // GiB tier so firmware reservation does not exclude a nominal 8 GB computer.
  return Number.isFinite(machine.memoryBytes) && Math.round(machine.memoryBytes / 1024 ** 3) >= 8
    && ['macos', 'windows', 'linux'].includes(machine.osFamily)
    && ['aarch64', 'arm64', 'x86_64', 'x64'].includes(machine.arch) ? STARTER : null;
}

/** A local run receipt can establish exact-file execution independently of the
 * catalog's older runner list. Never treat mere download availability as proof. */
export function hasPinnedStarterProof(): boolean {
  return proof.schemaVersion === 'hugging-bay.starter-proof.v1' && proof.status === 'complete'
    && proof.artifactId === STARTER.id && proof.repo === STARTER.repo && proof.file === STARTER.file
    && proof.sha256 === STARTER.sha256 && proof.sizeBytes === STARTER.size
    && proof.templateSha256 === STARTER.templateSha256 && proof.systemPrompt === STARTER.systemPrompt
    && proof.completedCases === 20 && proof.hashesVerified && proof.modelFilesDeleted && proof.nativeSmokePassed;
}

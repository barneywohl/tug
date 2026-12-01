export type GpuSpec = {
  id: string;
  label: string;
  vramGb: number;
  unified?: boolean;
  family?: string;
};

export const gpuSpecs: readonly GpuSpec[];

/** @param id GPU preset id (case-insensitive). */
export function gpuById(id?: string): GpuSpec | null;

import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { api, type Prefs } from "./bridge";
import { isTauri } from "./tauri";

export type Feature024 = "storage" | "hfSearch" | "presets" | "hardwareReco";
export type Features024 = Record<Feature024, boolean>;
export const OFF_024: Features024 = { storage: false, hfSearch: false, presets: false, hardwareReco: false };
export function features024(p?: Prefs | null): Features024 {
  return {
    storage: p?.desktopStorageManager === true,
    hfSearch: p?.desktopHfSearch === true,
    presets: p?.desktopPromptPresets === true,
    hardwareReco: p?.desktopHardwareRecommendation === true,
  };
}
export function useFeatures024(): Features024 {
  const [value, setValue] = useState(OFF_024);
  useEffect(() => {
    let alive = true;
    const refresh = () => { void api.prefsGet().then(p => { if (alive) setValue(features024(p)); }).catch(() => {}); };
    refresh(); window.addEventListener("hb:desktop-features-changed", refresh);
    return () => { alive = false; window.removeEventListener("hb:desktop-features-changed", refresh); };
  }, []);
  return value;
}
async function native<T>(cmd: string, args?: Record<string, unknown>): Promise<T> {
  if (!isTauri) throw new Error("Open the desktop app to use this feature.");
  return invoke<T>(cmd, args);
}
export type StoredModel = { id: string; name: string; bytes: number | null; canDelete: boolean };
export type StorageView024 = { path: string; bytes: number; freeBytes: number; models: StoredModel[]; busy: boolean };
export type PromptPreset = { name: string; systemPrompt: string };
export type PresetFile = { version: 1; presets: PromptPreset[] };
export const tools024 = {
  setFeature: async (feature: Feature024, enabled: boolean) => {
    const prefs = await native<Prefs>("desktop_feature_set", { feature, enabled });
    window.dispatchEvent(new Event("hb:desktop-features-changed")); return prefs;
  },
  storage: () => native<StorageView024>("storage_view"),
  deleteModel: (id: string) => native<StorageView024>("storage_delete_model", { id }),
  presets: () => native<PresetFile>("prompt_presets_get"),
  importPresets: (json: string) => native<PresetFile>("prompt_presets_import", { json }),
  deletePreset: (name: string) => native<PresetFile>("prompt_presets_delete", { name }),
  pickPresets: () => native<string | null>("prompt_presets_pick_json"),
  exportPresets: () => native<string | null>("prompt_presets_export"),
};
export function error024(error: unknown): string { return error instanceof Error ? error.message : String(error); }

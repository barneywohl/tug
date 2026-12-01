// @vitest-environment jsdom
import { createElement } from 'react';
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { api } from '../lib/bridge';
import * as prep from './prep';
import type { Job } from '../lib/bridge';
import * as automatic from '../lib/automatic-runtime';
import * as capability from '../lib/desktop-run-capability';
import { ChatHandoff, signedPickName } from './ChatHandoff';

const SMALL_SIZE = 484_219_808;
function fixtureJob(over: Partial<Job> = {}): Job {
  return { id: "job-1", programId: "hf-model-lmstudio-community-qwen3-0-6b-gguf", name: "Qwen 3", fileName: "Qwen3-0.6B-Q4_K_M.gguf", url: "https://example.invalid/q.gguf", expectedSha256: null, state: "getting", bytesDone: 196_000_000, bytesTotal: SMALL_SIZE, speedBps: 24_000_000, etaSeconds: 12, etaWithheld: false, resumable: true, bytesVerifiedOnDisk: false, strikes: 0, resumedAtPct: null, queuedBehind: null, failReason: null, checkProgress: 0, check: null, handoff: false, newVersion: false, etag: null, partPath: "", finalPath: "", clearedBytes: null, libraryModelId: null, managed: true, ...over } as Job;
}

const repo = 'bartowski/google_gemma-3-4b-it-GGUF';
const sha = 'a'.repeat(64);
const fit = {class:'fits' as const,needsBytes:140,machineBytes:16 * 1024 ** 3};
const choice: automatic.RuntimeChoice = {runtime:'mlx',key:'gemma3-4b',modelId:'native-gemma',repo:'mlx-community/gemma-3-4b-it-4bit',
  explanation:'MLX: qualified.',sizeBytes:100,sha256:'b'.repeat(64),fit,
  authority:{kind:'compiled-physical-qualification',public:true,pairedRepo:repo},
  plan:{schemaVersion:'hugging-bay.desktop-run-plan.v1',status:'ready_to_download',reason:'qualified-native-mlx-snapshot',
    selection:{artifactId:'native-gemma',repo:'mlx-community/gemma-3-4b-it-4bit',runtime:{id:'mlx-lm'},path:'model.safetensors',
      sha256:'b'.repeat(64),revision:'c'.repeat(40),sizeBytes:100,contextTokens:4096,fit}}};

function answer(task = 'image-text-to-text') {
  return {artifactId:'catalog-gemma',program:{id:'catalog-gemma',repo,name:'Gemma',task},
    sourcePlan:{artifact:{repo,task,visibility:'public'},serve:{downloadReady:false,readiness:'blocked'},files:[]},
    files:[],downloadReady:false,reasonCodes:['incomplete-manifest','unverified-bytes']};
}

beforeEach(() => {
  vi.spyOn(api,'machineMemory').mockResolvedValue({bytes:16 * 1024 ** 3,gb:16,label:'this Mac',osFamily:'macos'});
  vi.spyOn(automatic,'automaticRuntime').mockImplementation(async (source,plan) => automatic.bindRuntimeChoice(choice,plan!,source));
  vi.spyOn(automatic,'prepareMlx').mockResolvedValue('native-gemma');
  vi.spyOn(capability,'planChatConfirmation').mockResolvedValue({schemaVersion:'hugging-bay.desktop-run-plan.v1',
    status:'unavailable',reason:'plan-not-downloadable',selection:null});
});
afterEach(() => { cleanup(); vi.restoreAllMocks(); });

describe('native default handoff', () => {
  it('downloads its qualified MLX closure while the separate GGUF mirror is incomplete', async () => {
    const source = answer();
    vi.spyOn(api,'serveCheck').mockResolvedValue(source as never);
    const ready = vi.fn();
    render(createElement(ChatHandoff,{target:{model:'catalog-gemma',repo},onReady:ready,onBrowse:vi.fn()}));
    const download = await screen.findByRole('button',{name:'Download and chat'});
    expect(screen.getByText('Text chat only. Image input is not supported here.')).toBeTruthy();
    fireEvent.click(download);
    await waitFor(() => expect(ready).toHaveBeenCalledWith('native-gemma'));
    expect(capability.planChatConfirmation).not.toHaveBeenCalled();
    expect(source.sourcePlan.serve.downloadReady).toBe(false);
    expect(source.sourcePlan.files).toEqual([]);
  });

  it('keeps a single inventory file on GGUF and enforces its nested hash pin', async () => {
    vi.spyOn(api,'serveCheck').mockResolvedValue(answer('text-generation') as never);
    vi.mocked(capability.planChatConfirmation).mockResolvedValue({schemaVersion:'hugging-bay.desktop-run-plan.v1',
      status:'ready_to_download',reason:'verified-file',selection:{path:'peer.gguf',sha256:'d'.repeat(64),sizeBytes:100,fit}});
    render(createElement(ChatHandoff,{target:{model:'catalog-gemma',repo,files:[{path:'peer.gguf',sha256:sha,sizeBytes:100}]},
      onReady:vi.fn(),onBrowse:vi.fn()}));
    await screen.findByText('The link’s file hash does not match. Review the model page.');
    expect(capability.planChatConfirmation).toHaveBeenCalledWith(expect.objectContaining({target:expect.objectContaining({file:'peer.gguf',sha256:sha})}));
    expect(automatic.prepareMlx).not.toHaveBeenCalled();
    expect(screen.queryByRole('button',{name:'Download and chat'})).toBeNull();
  });

  it('starts a preconfirmed download without a second button once every check passes', async () => {
    vi.spyOn(api,'serveCheck').mockResolvedValue(answer() as never);
    const ready = vi.fn();
    render(createElement(ChatHandoff,{target:{model:'catalog-gemma',repo},preconfirmed:true,onReady:ready,onBrowse:vi.fn()}));
    await waitFor(() => expect(ready).toHaveBeenCalledWith('native-gemma'));
    expect(automatic.prepareMlx).toHaveBeenCalledTimes(1);
  });

  it('never auto-starts a preconfirmed download whose pinned hash does not match', async () => {
    vi.spyOn(api,'serveCheck').mockResolvedValue(answer('text-generation') as never);
    vi.mocked(capability.planChatConfirmation).mockResolvedValue({schemaVersion:'hugging-bay.desktop-run-plan.v1',
      status:'ready_to_download',reason:'verified-file',selection:{path:'peer.gguf',sha256:'d'.repeat(64),sizeBytes:100,fit}});
    const ready = vi.fn();
    render(createElement(ChatHandoff,{target:{model:'catalog-gemma',repo,files:[{path:'peer.gguf',sha256:sha,sizeBytes:100}]},
      preconfirmed:true,onReady:ready,onBrowse:vi.fn()}));
    await screen.findByText('The link’s file hash does not match. Review the model page.');
    expect(automatic.prepareMlx).not.toHaveBeenCalled();
    expect(ready).not.toHaveBeenCalled();
  });
});

it.each([false, true])('requires the exact digest on a preconfirmed catalog card (%s)', async (pinned) => {
  const file = 'gemma-Q4_K_M.gguf';
  const source = { ...answer('text-generation'), downloadReady: true, reasonCodes: [] };
  const job = fixtureJob({ state: 'getting' });
  const verified = { ...job, state: 'ready' as const, libraryModelId: 'installed-gemma', check: { verdict: 'matched' as const, actualSha256: sha } };
  const ready = vi.fn();
  let deliver: (next: typeof job) => void = () => {};
  vi.spyOn(api, 'serveCheck').mockResolvedValue(source as never);
  vi.mocked(capability.planChatConfirmation).mockResolvedValue({
    schemaVersion: 'hugging-bay.desktop-run-plan.v1', status: 'ready_to_download', reason: 'verified-file',
    selection: { path: file, sha256: sha, sizeBytes: 100, fit },
  });
  const prepare = vi.spyOn(prep, 'prepProgram').mockResolvedValue({ kind: 'started', program: source.program as never, job });
  vi.spyOn(api.downloads, 'list').mockResolvedValue([job]);
  vi.spyOn(api.downloads, 'onJob').mockImplementation(async callback => { deliver = callback; return () => {}; });
  const target = { model: 'catalog-gemma', repo, file, ...(pinned ? { sha256: sha } : {}), sizeBytes: 100, runtime: 'gguf' as const,
    shownAs: { uploader: 'bartowski', name: 'Gemma', repo, file, sizeBytes: 100 } };
  render(createElement(ChatHandoff, { target, preconfirmed: true, onReady: ready, onBrowse: vi.fn() }));
  if (!pinned) {
    expect(await screen.findByRole('button', { name: 'Download and chat' })).toBeTruthy();
    expect(prepare).not.toHaveBeenCalled();
    expect(ready).not.toHaveBeenCalled();
    return;
  }
  await screen.findByRole('progressbar', { name: 'Model download' });
  expect(prepare).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ id: target.model }), 'chat', expect.any(Number), file, { repo, sha256: sha, sizeBytes: 100 });
  expect(ready).not.toHaveBeenCalled();
  deliver(verified as typeof job);
  await waitFor(() => expect(ready).toHaveBeenCalledExactlyOnceWith('installed-gemma'));
});

describe('signedPickName', () => {
  it('distinguishes related signed and linked models', () => {
    const name = import.meta.env.VITE_HB_TUG_UX_POLISH_1118 === '1' ? 'Qwen 3 4B' : 'Qwen3-4B-GGUF';
    expect(signedPickName('Qwen/Qwen3-4B-GGUF', 'lmstudio-community/Qwen3-0.6B-GGUF')).toBe(name);
    expect(signedPickName('Qwen/Qwen3-4B-GGUF', 'unsloth/Qwen3-4B-GGUF')).toBe('Qwen3-4B-GGUF');
  });
});

it('uses the checked GGUF download inside the build card without a second confirmation',async()=>{
 const source={...answer('text-generation'),downloadReady:true,reasonCodes:[]};
 vi.spyOn(api,'serveCheck').mockResolvedValue(source as never);
 vi.mocked(capability.planChatConfirmation).mockResolvedValue({schemaVersion:'hugging-bay.desktop-run-plan.v1',status:'ready_to_download',reason:'verified-file',selection:{path:'coder.gguf',sha256:sha,sizeBytes:5e9,fit}});
 const job=fixtureJob({bytesDone:2e9,bytesTotal:5e9,etaSeconds:125});
 const prepare=vi.spyOn(prep,'prepProgram').mockResolvedValue({kind:'started',program:source.program as never,job});
 vi.spyOn(api.downloads,'list').mockResolvedValue([job]);vi.spyOn(api.downloads,'onJob').mockResolvedValue(()=>{});
 render(createElement(ChatHandoff,{target:{model:'catalog-gemma',repo,runtime:'gguf'},purpose:'build',preconfirmed:true,onReady:vi.fn(),onBrowse:vi.fn()}));
 await screen.findByRole('progressbar',{name:'Model download'});
 expect(prepare).toHaveBeenCalledOnce();expect(screen.queryByRole('button',{name:'Get it and build'})).toBeNull();
 expect(screen.queryByRole('heading',{name:'Your chat model'})).toBeNull();expect(screen.getByText('Start the build when the model is ready.')).toBeTruthy();
});

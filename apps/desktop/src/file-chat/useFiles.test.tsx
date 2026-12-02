// @vitest-environment jsdom
import { Blob as NodeBlob, File as NodeFile } from 'node:buffer';
import {act, cleanup, renderHook, waitFor} from '@testing-library/react';
import {afterEach, expect, it, vi} from 'vitest';
import {useFiles, type FileState} from './useFiles';
import {fileApi, type FileProgress, type FileView} from './api';
import {api} from '../lib/api';
vi.mock('./api', () => ({fileApi: {
 status: vi.fn(async () => ({installed: true, available: true})),
 view: vi.fn(async () => ({documents: [], warnings: []})),
 progress: vi.fn(async () => () => {}),
 import: vi.fn(),
 importBytes: vi.fn(),
 install: vi.fn(async () => {}),
 pick: vi.fn(),
 remove: vi.fn(),
 cancel: vi.fn(async () => {}),
}}));
vi.mock('../lib/api', () => ({api: {onFileDrop: vi.fn(async () => () => {})}}));
afterEach(() => {
 cleanup();
 vi.resetAllMocks();
 vi.unstubAllGlobals();
 Reflect.deleteProperty(navigator, 'clipboard');
});
const doc = {id:'ready', name:'notes.pdf', kind:'pdf', pages:1};
it('completes the first attachment if the composer rerenders before its backing chat arrives', async () => {
 let completeImport!: (view: {documents: typeof doc[]; warnings: string[]}) => void;
 vi.mocked(fileApi.import).mockImplementationOnce(() => new Promise(resolve => { completeImport = resolve; }));
 const {result,rerender} = renderHook(({chatId}: {chatId: string | null}) => useFiles({
  enabled: true, disabled: false, chatId, ensureChat: async () => 'new',
 }), {initialProps: {chatId: null} as {chatId: string | null}});
 let pending!: Promise<void>;
 act(() => { pending = result.current.attach(['/notes.pdf']); });
 await waitFor(() => expect(fileApi.import).toHaveBeenCalledOnce());
 rerender({chatId: null});
 await act(async () => { completeImport({documents: [doc], warnings: []}); await pending; });
 expect(result.current.state.documents).toEqual([doc]);
 expect(result.current.state.attempts).toEqual([]);
 rerender({chatId: 'new'});
 expect(result.current.state.documents).toEqual([doc]);
});

const empty = {documents: [], warnings: []};
const fileState: FileState = { ...empty, installed: false, available: true, attempts: [], error: null, progress: null };
const blobFile = (name: string, type: string, content: string) => new NodeFile([content], name, {type}) as unknown as File;

function panel(options: Partial<Parameters<typeof useFiles>[0]> = {}) {
 const props = {enabled: true, disabled: false, chatId: 'chat' as string | null, ensureChat: async () => 'chat', ...options};
 return renderHook(({chatId}) => useFiles({...props, chatId}), {initialProps: {chatId: props.chatId}});
}

function clipboard(value: object) {
 vi.stubGlobal('File', NodeFile);
 vi.stubGlobal('Blob', NodeBlob);
 Object.defineProperty(navigator, 'clipboard', {configurable: true, value});
}

it.each([{enabled: false}, {disabled: true}, {fixture: fileState}])('keeps gated panels from importing %#', async options => {
 const {result} = panel(options);
 await act(async () => {
  await result.current.attach(['/notes.pdf']);
  await result.current.attachBlobs([blobFile('notes.txt', 'text/plain', 'notes')]);
  await result.current.paste();
  await result.current.retry('missing');
  result.current.dismiss('missing');
 });
 expect(fileApi.import).not.toHaveBeenCalled();
 expect(fileApi.importBytes).not.toHaveBeenCalled();
});

it('reports status and initial view failures and disposes both listeners', async () => {
 vi.mocked(fileApi.status).mockRejectedValueOnce('file service unavailable');
 vi.mocked(fileApi.view).mockRejectedValueOnce(new Error('unable to read the conversation'));
 const stopProgress = vi.fn();
 const stopDrop = vi.fn();
 vi.mocked(fileApi.progress).mockResolvedValueOnce(stopProgress);
 vi.mocked(api.onFileDrop).mockResolvedValueOnce(stopDrop);
 const {result, unmount} = panel();
 await waitFor(() => expect(result.current.state.available).toBe(false));
 expect(result.current.state.error).toMatch(/unavailable|unable to read/);
 unmount();
 expect(stopProgress).toHaveBeenCalledOnce();
 expect(stopDrop).toHaveBeenCalledOnce();
});

it('preserves the working file when a different file fails, then retries and dismisses by id', async () => {
 const {result} = panel();
 vi.mocked(fileApi.import)
  .mockResolvedValueOnce({documents: [doc], warnings: []})
  .mockResolvedValueOnce({documents: [doc], warnings: ['bad document']})
  .mockRejectedValueOnce('reader refused')
  .mockResolvedValueOnce({documents: [doc, {...doc, id: 'second', name: 'bad.pdf'}], warnings: []});
 await act(() => result.current.attach(['/test/notes.pdf', 'C:\\temp\\bad.pdf', '/another.pdf']));
 expect(result.current.state.documents).toEqual([doc]);
 const [bad, another] = result.current.state.attempts!;
 expect(bad).toMatchObject({name: 'bad.pdf', state: 'failed', error: 'bad document'});
 expect(another).toMatchObject({name: 'another.pdf', state: 'failed', error: 'reader refused'});
 await act(() => result.current.retry(bad.id));
 act(() => result.current.dismiss(another.id));
 expect(result.current.state.attempts).toEqual([]);
 expect(result.current.state.documents).toHaveLength(2);
});

it('uses the native picker and handles cancel and errors', async () => {
 const {result} = panel();
 vi.mocked(fileApi.pick).mockResolvedValueOnce(['/notes.pdf']).mockResolvedValueOnce([]).mockRejectedValueOnce('permission refused');
 vi.mocked(fileApi.import).mockResolvedValueOnce({documents: [doc], warnings: []});
 await act(async () => expect(await result.current.pick(true)).toBe(true));
 await act(async () => expect(await result.current.pick()).toBe(false));
 await act(async () => expect(await result.current.pick()).toBe(false));
 expect(vi.mocked(fileApi.pick).mock.calls).toEqual([[true], [false], [false]]);
 expect(result.current.state.error).toBe('permission refused');
});

it('keeps local previews scoped to the file, removes them and revokes image URLs', async () => {
 const createObjectURL = vi.fn(() => 'blob:attachment');
 const revokeObjectURL = vi.fn();
 vi.stubGlobal('URL', class extends URL {
  static createObjectURL = createObjectURL;
  static revokeObjectURL = revokeObjectURL;
 });
 const text = {...doc, id: 'text', name: 'notes.txt'};
 const image = {...doc, id: 'image', name: 'view.png', image: true};
 vi.mocked(fileApi.importBytes)
  .mockResolvedValueOnce({documents: [text], warnings: []})
  .mockResolvedValueOnce({documents: [text, image], warnings: []});
 vi.mocked(fileApi.remove).mockResolvedValueOnce({documents: [text], warnings: []});
 const {result, rerender} = panel();
 await act(() => result.current.attachBlobs([blobFile('notes.txt', 'text/plain', 'synthetic notes')]));
 expect(result.current.previews.text).toEqual({text: 'synthetic notes'});
 await act(() => result.current.attachBlobs([blobFile('view.png', 'image/png', 'synthetic image')]));
 expect(result.current.previews.image).toEqual({url: 'blob:attachment'});
 await act(() => result.current.remove('image'));
 expect(fileApi.remove).toHaveBeenCalledWith('chat', 'image');
 expect(revokeObjectURL).toHaveBeenCalledWith('blob:attachment');
 rerender({chatId: 'other'});
 await waitFor(() => expect(result.current.previews).toEqual({}));
});

it('rejects duplicate-name previews while keeping both attachment ids', async () => {
 const first = {...doc, id: 'first', name: 'notes.txt'};
 const second = {...doc, id: 'second', name: 'notes.txt'};
 vi.mocked(fileApi.importBytes)
  .mockResolvedValueOnce({documents: [first], warnings: []})
  .mockResolvedValueOnce({documents: [first, second], warnings: []});
 const {result} = panel();
 await act(() => result.current.attachBlobs([blobFile('notes.txt', 'text/plain', 'one'), blobFile('notes.txt', 'text/plain', 'two')]));
 expect(result.current.state.documents).toEqual([first, second]);
 expect(result.current.previews).toEqual({});
});

it('reads text and typed clipboard data, selecting the preferred representation once', async () => {
 const text = {...doc, id: 'plain', name: 'pasted-text.txt'};
 const typed = {...doc, id: 'typed', name: 'pasted-code.json'};
 const {result} = panel();
 clipboard({readText: async () => 'synthetic plain text'});
 vi.mocked(fileApi.importBytes).mockResolvedValueOnce({documents: [text], warnings: []});
 await act(() => result.current.paste());
 expect(result.current.previews.plain).toEqual({text: 'synthetic plain text'});
 const getType = vi.fn(async () => new NodeBlob(['{"sample":true}'], {type: 'application/json'}));
 clipboard({read: async () => [{types: ['text/plain', 'application/json'], getType}, {types: ['application/unknown']}]});
 vi.mocked(fileApi.importBytes).mockResolvedValueOnce({documents: [text, typed], warnings: []});
 await act(() => result.current.paste());
 expect(getType).toHaveBeenCalledExactlyOnceWith('application/json');
 expect(result.current.previews.typed).toEqual({text: '{"sample":true}'});
});

it.each([
 [{}, 'Clipboard access was unavailable'],
 [{readText: async () => ''}, 'No supported clipboard content'],
 [{read: async () => Array.from({length: 21}, () => ({}))}, 'Paste up to 20 files'],
 [{read: async () => [{types: ['text/plain'], getType: async () => { throw new Error('request refused'); }}]}, 'Clipboard access was unavailable'],
])('fails closed when clipboard input is unsupported or refused %#', async (input, message) => {
 clipboard(input);
 const {result} = panel();
 await act(() => result.current.paste());
 expect(result.current.state.error).toContain(message);
 expect(fileApi.importBytes).not.toHaveBeenCalled();
});

it('refuses oversized native paste batches before import', async () => {
 const {result} = panel();
 const large = blobFile('large.txt', 'text/plain', 'chunk');
 Object.defineProperty(large, 'size', {value: 26 * 1024 * 1024});
 await act(() => result.current.attachBlobs([large]));
 expect(result.current.state.error).toContain('25 MB');
 await act(() => result.current.attachBlobs(Array.from({length: 21}, () => large)));
 expect(result.current.state.error).toContain('20 files');
 expect(fileApi.importBytes).not.toHaveBeenCalled();
});

it('does not retarget a pending file or native progress after a chat switch', async () => {
 let settle!: (view: FileView) => void;
 let onProgress!: (progress: FileProgress) => void;
 vi.mocked(fileApi.progress).mockImplementationOnce(async callback => {
  onProgress = callback;
  return () => {};
 });
 vi.mocked(fileApi.import).mockImplementationOnce(() => new Promise(resolve => { settle = resolve; }));
 const {result, rerender} = panel();
 let pending!: Promise<void>;
 act(() => { pending = result.current.attach(['/notes.pdf']); });
 await waitFor(() => expect(fileApi.import).toHaveBeenCalledOnce());
 const job = vi.mocked(fileApi.import).mock.calls[0][2];
 act(() => {
  onProgress({jobId: 'wrong', phase: 'extract', name: 'wrong', done: 1, total: 1});
  onProgress({jobId: job, phase: 'extract', name: 'notes.pdf', done: 1, total: 2});
 });
 expect(result.current.state.progress?.name).toBe('notes.pdf');
 rerender({chatId: 'other'});
 await act(async () => { settle({documents: [doc], warnings: []}); await pending; });
 expect(fileApi.cancel).toHaveBeenCalledWith(job);
 expect(result.current.state.documents).toEqual([]);
});

it('tracks explicit cancellation, install results and failed removal', async () => {
 const {result} = panel();
 act(() => result.current.beginSearch('query'));
 expect(result.current.busy).toBe(true);
 act(() => result.current.cancel());
 expect(fileApi.cancel).toHaveBeenCalledWith('query');
 act(() => result.current.endSearch('query'));
 expect(result.current.busy).toBe(false);
 await act(() => result.current.install());
 expect(result.current.state.installed).toBe(true);
 vi.mocked(fileApi.install).mockRejectedValueOnce(new Error('install failed'));
 await act(() => result.current.install());
 expect(result.current.state.error).toBe('install failed');
 vi.mocked(fileApi.remove).mockRejectedValueOnce('file is busy');
 await act(() => result.current.remove('ready'));
 expect(result.current.state.error).toBe('file is busy');
});

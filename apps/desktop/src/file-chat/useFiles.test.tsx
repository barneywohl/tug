// @vitest-environment jsdom
import {act, cleanup, renderHook, waitFor} from '@testing-library/react';
import {afterEach, expect, it, vi} from 'vitest';
import {useFiles} from './useFiles';
import {fileApi} from './api';
vi.mock('./api', () => ({fileApi: {status: vi.fn(async () => ({installed: true, available: true})), view: vi.fn(async () => ({documents: [], warnings: []})), progress: vi.fn(async () => () => {}), import: vi.fn(), cancel: vi.fn(async () => {})}}));
vi.mock('../lib/api', () => ({api: {onFileDrop: vi.fn(async () => () => {})}}));
afterEach(() => {cleanup(); vi.clearAllMocks();});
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

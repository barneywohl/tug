// @vitest-environment jsdom
import {act,cleanup,render,screen,fireEvent,within} from '@testing-library/react';import{afterEach,expect,it,vi}from'vitest';import{Library}from'./Library';import{api}from'../lib/api';import{api as bridge}from'../lib/bridge';
afterEach(()=>{cleanup();vi.restoreAllMocks();});
async function setup(deleted:any[]=[],models:any[]=[],status:any={state:'idle'}){let drop!:(paths:string[])=>Promise<void>;const view:any={models,answers:[],deleted,usedBytes:0,totalBytes:100,availableBytes:90,machineBytes:16e9,bytesOnDisk:true};vi.spyOn(api,'libraryGet').mockResolvedValue(view);vi.spyOn(api,'chatsGet').mockResolvedValue({session:{},chats:[]}as any);vi.spyOn(api,'engineStatus').mockResolvedValue(status);vi.spyOn(api,'onEngineEvent').mockResolvedValue(()=>{});vi.spyOn(api,'onFileDrop').mockImplementation(async fn=>{drop=fn as any;return()=>{}});vi.spyOn(bridge.downloads,'list').mockResolvedValue([]);vi.spyOn(bridge.downloads,'onJob').mockResolvedValue(()=>{});render(<Library onChat={()=>{}}onBrowse={()=>{}}onOpenAnswer={()=>{}}/>);await screen.findByText('Library');await act(()=>Promise.resolve());return{drop};}
it('BUG23: unsupported drops explain why nothing was imported',async()=>{const{drop}=await setup();await act(()=>drop(['/synthetic/image.png']));expect(screen.getByRole('alert').textContent).toMatch(/GGUF/i);});
it('BUG23: failed file checks show the error and a checking state',async()=>{const{drop}=await setup();let reject!:(e:Error)=>void;vi.spyOn(api,'libraryImportFile').mockImplementation(()=>new Promise((_r,j)=>{reject=j}));let pending!:Promise<void>;act(()=>{pending=drop(['/synthetic/model.gguf']);});expect(screen.getByText(/Checking this file/)).toBeTruthy();await act(async()=>{reject(Error('Wait for the storage operation to finish.'));await pending;});expect(screen.getByRole('alert').textContent).toContain('storage operation');});

const deletedModel = { kind: 'model', item: { id: 'm', name: 'Synthetic model', path: '/synthetic/model.gguf' }, deletedAt: '' };
const emptyView = { models: [], answers: [], deleted: [], usedBytes: 0, totalBytes: 100, availableBytes: 90, machineBytes: 16e9, bytesOnDisk: false };

it('Delete forever identifies the target, focuses Cancel, and acts only after affirmative confirmation', async () => {
  await setup([deletedModel, { ...deletedModel, item: { ...deletedModel.item, id: 'second', name: 'Second model' } }]);
  const remove = vi.spyOn(api, 'libraryDeleteForever').mockResolvedValue(emptyView);
  const opener = screen.getAllByRole('button', { name: 'Delete forever' })[1];
  fireEvent.click(opener);
  let dialog = screen.getByRole('alertdialog', { name: /Second model/ });
  const cancel = within(dialog).getByRole('button', { name: 'Cancel' });
  expect(document.activeElement).toBe(cancel);
  expect(remove).not.toHaveBeenCalled();
  fireEvent.click(cancel);
  expect(document.activeElement).toBe(opener);
  fireEvent.click(opener);
  dialog = screen.getByRole('alertdialog');
  fireEvent.keyDown(dialog, { key: 'Tab', shiftKey: true });
  expect(document.activeElement).toBe(within(dialog).getByRole('button', { name: 'Delete forever' }));
  fireEvent.keyDown(dialog, { key: 'Escape' });
  expect(screen.queryByRole('alertdialog')).toBeNull();
  expect(document.activeElement).toBe(opener);
  expect(remove).not.toHaveBeenCalled();
  fireEvent.click(opener);
  await act(async () => fireEvent.click(within(screen.getByRole('alertdialog')).getByRole('button', { name: 'Delete forever' })));
  expect(remove).toHaveBeenCalledExactlyOnceWith('second');
});

function confirm(action: string) {
  fireEvent.click(within(screen.getByRole('alertdialog')).getByRole('button', { name: action }));
}

it('a running-model delete explains that the model must stop first', async () => {
  await setup([deletedModel]);
  vi.spyOn(api, 'libraryDeleteForever').mockRejectedValue(Error('model_loaded'));
  fireEvent.click(screen.getByRole('button', { name: 'Delete forever' }));
  confirm('Delete forever');
  expect((await screen.findByRole('alert')).textContent).toContain('Stop the model, then delete it');
});

// A-stop-delete (0.2.115): a reliable Stop, and delete always stops first.
const running:any={id:'m',name:'Synthetic model',path:'/synthetic/model.gguf',addedAt:'2026-01-01T00:00:00Z',checked:true,appManaged:true,purpose:'',sizeBytes:1e9,fit:{class:'fits'},chatCandidate:true};
it('A-stop-delete: the running model has a Stop button that unloads it and the row stops showing running',async()=>{await setup([],[running],{state:'ready',modelId:'m'});expect(screen.getByText(/Running now/)).toBeTruthy();const unload=vi.spyOn(api,'engineUnload').mockImplementation(async()=>{vi.mocked(api.engineStatus).mockResolvedValue({state:'idle',modelId:null}as any);});fireEvent.click(screen.getByRole('button',{name:/^Stop$/}));await act(()=>Promise.resolve());await act(()=>Promise.resolve());expect(unload).toHaveBeenCalledTimes(1);expect(screen.queryByText(/Running now/)).toBeNull();expect(screen.queryByRole('button',{name:/^Stop$/})).toBeNull();});
it('Stop and delete sends a single target-bound operation and keeps the row on native timeout', async () => {
  await setup([], [running], { state: 'ready', modelId: 'm' });
  const unload = vi.spyOn(api, 'engineUnload').mockResolvedValue();
  const remove = vi.spyOn(api, 'libraryDelete').mockRejectedValue(Error('unload_timeout'));
  fireEvent.click(screen.getByRole('button', { name: /^Delete/ }));
  expect(remove).not.toHaveBeenCalled();
  confirm('Stop and delete');
  expect((await screen.findByRole('alert')).textContent).toContain('still stopping');
  expect(screen.getByRole('heading', { name: /Synthetic model/ })).toBeTruthy();
  expect(remove).toHaveBeenCalledExactlyOnceWith('m');
  expect(unload).not.toHaveBeenCalled();
});

it('a running-model switch cannot make the soft-delete dialog unload a different model', async () => {
  await setup([], [running], { state: 'ready', modelId: 'm' });
  const unload = vi.spyOn(api, 'engineUnload').mockResolvedValue();
  const remove = vi.spyOn(api, 'libraryDelete').mockResolvedValue({ ...emptyView, deleted: [deletedModel] } as never);
  fireEvent.click(screen.getByRole('button', { name: /^Delete/ }));
  vi.mocked(api.engineStatus).mockResolvedValue({ state: 'ready', modelId: 'different' } as never);
  await act(async () => confirm('Stop and delete'));
  expect(remove).toHaveBeenCalledExactlyOnceWith('m');
  expect(unload).not.toHaveBeenCalled();
  expect(screen.getByText('Recently deleted')).toBeTruthy();
});

it('Delete forever leaves another running model alone and retains the deleted entry on native refusal', async () => {
  await setup([deletedModel], [], { state: 'ready', modelId: 'different' });
  const forever = vi.spyOn(api, 'libraryDeleteForever').mockRejectedValue(Error('model_loaded'));
  const unload = vi.spyOn(api, 'engineUnload').mockResolvedValue();
  fireEvent.click(screen.getByRole('button', { name: 'Delete forever' }));
  confirm('Delete forever');
  const alert = await screen.findByRole('alert');
  expect(alert.closest('.row-card')?.textContent).toContain('Synthetic model');
  expect(forever).toHaveBeenCalledExactlyOnceWith('m');
  expect(unload).not.toHaveBeenCalled();
  expect(screen.getByText('Recently deleted')).toBeTruthy();
});

it('A-stop-delete: deleting the model Tug uses clears the saved Tug local model',async()=>{localStorage.setItem('hb:tug:local-model',JSON.stringify({modelId:'m',name:'Synthetic model'}));await setup([{kind:'model',item:{id:'m',name:'Synthetic model',path:'/synthetic/model.gguf'},deletedAt:''}]);vi.spyOn(api,'libraryDeleteForever').mockResolvedValue({models:[],answers:[],deleted:[],usedBytes:0,totalBytes:100,availableBytes:90,machineBytes:16e9,bytesOnDisk:true}as any);fireEvent.click(screen.getByRole('button',{name:/^Delete forever$/}));confirm('Delete forever');await act(()=>Promise.resolve());await act(()=>Promise.resolve());expect(localStorage.getItem('hb:tug:local-model')).toBeNull();});
it('A-stop-delete: deleting another model keeps the saved Tug local model',async()=>{localStorage.setItem('hb:tug:local-model',JSON.stringify({modelId:'keep',name:'Kept'}));await setup([{kind:'model',item:{id:'m',name:'Synthetic model',path:'/synthetic/model.gguf'},deletedAt:''}]);vi.spyOn(api,'libraryDeleteForever').mockResolvedValue({models:[],answers:[],deleted:[],usedBytes:0,totalBytes:100,availableBytes:90,machineBytes:16e9,bytesOnDisk:true}as any);fireEvent.click(screen.getByRole('button',{name:/^Delete forever$/}));confirm('Delete forever');await act(()=>Promise.resolve());await act(()=>Promise.resolve());expect(localStorage.getItem('hb:tug:local-model')).toContain('keep');localStorage.removeItem('hb:tug:local-model');});

it.each([null, 0])('offers recovery instead of Chat for an unavailable model (%s bytes)', async sizeBytes => {
  await setup([], [{ ...running, appManaged: true, sizeBytes, chatCandidate: true }]);
  expect(screen.getByText(/file is unavailable or empty/i)).toBeTruthy();
  expect(screen.queryByRole('button', { name: 'Chat' })).toBeNull();
  expect(screen.getByRole('button', { name: 'Browse models' })).toBeTruthy();
});

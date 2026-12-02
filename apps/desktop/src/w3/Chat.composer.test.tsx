// @vitest-environment jsdom
import { createElement } from 'react';
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, expect, it, vi } from 'vitest';
import { Chat } from './Chat';
import { initialState } from './chatMachine';
import { api, type MeasuredModel } from '../lib/api';
import { fileApi, type FileSummary } from '../file-chat/api';
const model: MeasuredModel = {id:'qwen',name:'Qwen 3',path:'/review/qwen.gguf',addedAt:'',checked:true,appManaged:true,purpose:'Chat',sizeBytes:484e6,fit:{class:'fits',needsBytes:1e9,machineBytes:16e9}};
afterEach(() => { cleanup(); vi.restoreAllMocks(); });
function pasteFixture() {
  return render(createElement(Chat, { models:[model], os:'macos', onDiscover:()=>{}, onLibrary:()=>{}, chatWithFilesEnabled:true, fixture:{ files:{installed:true,available:true,documents:[],warnings:[],error:null,progress:null}, state:{...initialState(0),engine:{kind:'ready',modelId:model.id,modelName:model.name,device:'gpu',gpuExpected:true,readyAt:0}} } }));
}
it('preserves accompanying text at the selection when pasting an image, including its caret', () => {
  pasteFixture(); const input = screen.getByRole('textbox') as HTMLTextAreaElement;
  fireEvent.change(input,{target:{value:'Before replace after'}}); input.setSelectionRange(7,14);
  fireEvent.paste(input,{clipboardData:{files:[new File(['png'],'image.png',{type:'image/png'})],items:[],getData:()=> 'new text'}});
  expect(input.value).toBe('Before new text after');
  expect(input.selectionStart).toBe(15); expect(input.selectionEnd).toBe(15);
  expect(screen.getByRole('button', {name:'Add attachment'}).closest('.composer-card')).toBe(input.closest('.composer-card'));
});
it('keeps long plain text paste on the normal browser path and never sends it automatically', () => {
  const send = vi.spyOn(api,'chatSend'); pasteFixture();
  const event = new Event('paste',{bubbles:true,cancelable:true});
  Object.defineProperty(event,'clipboardData',{value:{files:[],items:[],getData:()=>'<b>literal text</b>\n'.repeat(2000)}});
  fireEvent(screen.getByRole('textbox'),event);
  expect(event.defaultPrevented).toBe(false); expect(send).not.toHaveBeenCalled();
});
it('handles WebView file items and only claims file drag events', () => {
  const view = pasteFixture(); const input = screen.getByRole('textbox');
  fireEvent.paste(input,{clipboardData:{files:[],items:[{kind:'file',getAsFile:()=>new File(['png'],'image.png',{type:'image/png'})}],getData:()=>''}});
  expect(screen.getByRole('button', {name:'Add attachment'}).closest('.composer-card')).toBe(input.closest('.composer-card'));
  const root=view.container.querySelector('.chat')!;
  const textDrop = new Event('drop',{bubbles:true,cancelable:true});
  Object.defineProperty(textDrop,'dataTransfer',{value:{types:['text/plain'],files:[],items:[]}}); fireEvent(root,textDrop);
  expect(textDrop.defaultPrevented).toBe(false);
  fireEvent.dragOver(root,{dataTransfer:{types:['Files']}});
  expect(screen.getByText('Drop files to attach')).toBeTruthy();
  fireEvent.dragLeave(root,{relatedTarget:null}); expect(screen.queryByText('Drop files to attach')).toBeNull();
});
it('restores the newest draft across an immediate route remount while an older native write is slow', async () => {
  const drafts: Record<string,string> = {};
  let release!: () => void;
  let writes = 0;
  vi.spyOn(api, 'draftSet').mockImplementation((id, text) => {
    if (++writes === 1) return new Promise<void>(resolve => { release = () => { drafts[id] = text; resolve(); }; });
    drafts[id] = text; return Promise.resolve();
  });
  const launch = vi.spyOn(api, 'chatsLaunch').mockImplementation(async () => ({ chats: [], drafts: {...drafts}, session: { cleanShutdown:true, hasRunBefore:true, lastChatId:null, activeModelId:model.id, firstLoadNarrated:true }, unexpectedClose:false, interruptedChatIds:[] }));
  vi.spyOn(api, 'engineStatus').mockResolvedValue({engine:'local',state:'ready',modelId:model.id,modelName:model.name,device:'gpu',gpuExpected:true});
  vi.spyOn(api, 'onEngineEvent').mockResolvedValue(()=>{});
  vi.spyOn(api, 'sessionSetActive').mockResolvedValue(undefined);
  const props = {models:[model],os:'macos',onDiscover:()=>{},onLibrary:()=>{}};
  const first = render(createElement(Chat, props));
  await waitFor(() => expect(screen.getByRole('textbox').hasAttribute('disabled')).toBe(false));
  fireEvent.change(screen.getByRole('textbox'), {target:{value:'Older text'}});
  fireEvent(window, new Event('pagehide'));
  fireEvent.change(screen.getByRole('textbox'), {target:{value:'Newest retained notes'}});
  first.unmount();
  render(createElement(Chat, props));
  await act(async () => { await Promise.resolve(); });
  expect(launch).toHaveBeenCalledTimes(1);
  await act(async () => { release(); });
  await waitFor(() => expect((screen.getByRole('textbox') as HTMLTextAreaElement).value).toBe('Newest retained notes'));
  expect(launch).toHaveBeenCalledTimes(2);
});
it('sends the draft through the real handler and leaves IME composition alone', async () => {
  const send = vi.spyOn(api, 'chatSend').mockResolvedValue({chat:{id:'chat-1',modelId:model.id,modelName:model.name,messages:[],createdAt:'',updatedAt:'',generating:true},messageId:'answer-1'});
  vi.spyOn(api, 'sessionSetActive').mockResolvedValue(undefined);
  render(createElement(Chat, {models:[model],os:'macos',onDiscover:()=>{},onLibrary:()=>{},fixture:{state:{...initialState(0),engine:{kind:'ready',modelId:model.id,modelName:model.name,device:'gpu',gpuExpected:true,readyAt:0}}}}));
  const button=screen.getByRole('button',{name:'Send'});
  expect(button.hasAttribute('disabled')).toBe(true);
  const input=screen.getByRole('textbox');
  fireEvent.change(input,{target:{value:'Hello from the composer'}});
  fireEvent.keyDown(input,{key:'Enter',isComposing:true});
  fireEvent.keyDown(input,{key:'Enter',shiftKey:true});
  expect(send).not.toHaveBeenCalled();
  await act(async()=>{fireEvent.click(button);});
  expect(send).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({modelId:'qwen',text:'Hello from the composer'}));
  expect((input as HTMLTextAreaElement).value).toBe('');
});

function smallModelChat(documents: FileSummary[] = []) {
  const small = { ...model, id: 'library-local-id', name: 'Qwen 3 1.7B', path: '/review/Qwen3-1.7B-Q4_K_M.gguf' };
  const send = vi.spyOn(api, 'chatSend').mockResolvedValue({
    chat: { id: 'chat-1', modelId: small.id, modelName: small.name, messages: [], createdAt: '', updatedAt: '', generating: true },
    messageId: 'answer-1',
  });
  vi.spyOn(api, 'sessionSetActive').mockResolvedValue(undefined);
  render(createElement(Chat, {
    models: [small], os: 'linux', onDiscover: () => {}, onLibrary: () => {}, chatWithFilesEnabled: true,
    fixture: {
      files: { installed: true, available: true, documents, warnings: [], error: null, progress: null },
      state: { ...initialState(0), engine: { kind: 'ready', modelId: small.id, modelName: small.name, device: 'cpu', gpuExpected: false, readyAt: 0 } },
    },
  }));
  return { small, send, input: screen.getByRole('textbox') as HTMLTextAreaElement };
}

it('sends detailed prose through the small local model', async () => {
  const { small, send, input } = smallModelChat();
  const request = 'Write a detailed research report comparing public transport options in three cities.';
  fireEvent.change(input, { target: { value: request } });
  await act(async () => { fireEvent.click(screen.getByRole('button', { name: 'Send' })); });
  expect(screen.queryByRole('region', { name: 'This job needs a larger model' })).toBeNull();
  expect(send).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ modelId: small.id, text: request }));
});

it('keeps a three-file request editable and sends it after narrowing to one file', async () => {
  const documents = ['alpha', 'beta', 'gamma'].map(id => ({ id, name: `${id}.txt`, kind: 'txt', pages: 1 }));
  const { small, send, input } = smallModelChat(documents);
  const request = 'Summarize these files.';
  fireEvent.change(input, { target: { value: request } });
  await act(async () => { fireEvent.click(screen.getByRole('button', { name: 'Send' })); });
  expect(screen.getByRole('region', { name: 'This job needs a larger model' })).toBeTruthy();
  expect(screen.getByRole('link', { name: 'Browse models' }).getAttribute('href')).toBe('#/app/discover');
  expect(input.value).toBe(request);
  expect(send).not.toHaveBeenCalled();

  const narrowed = 'Summarize @alpha.txt';
  fireEvent.change(input, { target: { value: narrowed } });
  expect(screen.queryByRole('region', { name: 'This job needs a larger model' })).toBeNull();
  await act(async () => { fireEvent.click(screen.getByRole('button', { name: 'Send' })); });
  expect(send).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ modelId: small.id, text: narrowed }));
});

it('recalls the last user turn with up-arrow and sends an explicit edit', async () => {
  const chat = {id:'chat-edit',modelId:model.id,modelName:model.name,messages:[{id:'u1',role:'user' as const,text:'Original question',complete:true,stopped:false},{id:'a1',role:'assistant' as const,text:'Original answer',complete:true,stopped:false}],createdAt:'',updatedAt:'',generating:false};
  const send = vi.spyOn(api, 'chatSend').mockResolvedValue({chat,messageId:'answer-edited'});
  vi.spyOn(api, 'sessionSetActive').mockResolvedValue(undefined);
  render(createElement(Chat, {models:[model],os:'macos',onDiscover:()=>{},onLibrary:()=>{},fixture:{state:{...initialState(0),chat,engine:{kind:'ready',modelId:model.id,modelName:model.name,device:'gpu',gpuExpected:true,readyAt:0}}}}));
  const input = screen.getByRole('textbox') as HTMLTextAreaElement;
  fireEvent.keyDown(input,{key:'ArrowUp'});
  expect(input.value).toBe('Original question');
  expect(screen.getByRole('button',{name:'Cancel edit'})).toBeTruthy();
  fireEvent.change(input,{target:{value:'Corrected question'}});
  await act(async()=>{fireEvent.keyDown(input,{key:'Enter'});});
  expect(send).toHaveBeenCalledWith(expect.objectContaining({chatId:'chat-edit',text:'Corrected question',editMessageId:'u1'}));
});

it('runs clear locally, preserving the previous conversation in history', async () => {
  const next = {id:'chat-new',modelId:model.id,modelName:model.name,messages:[],createdAt:'',updatedAt:'',generating:false};
  const fresh = vi.spyOn(api, 'chatNew').mockResolvedValue(next);
  const send = vi.spyOn(api, 'chatSend');
  const remove = vi.spyOn(api, 'chatDelete');
  vi.spyOn(api, 'sessionSetActive').mockResolvedValue(undefined);
  render(createElement(Chat, {models:[model],os:'macos',onDiscover:()=>{},onLibrary:()=>{},fixture:{state:{...initialState(0),engine:{kind:'ready',modelId:model.id,modelName:model.name,device:'gpu',gpuExpected:true,readyAt:0}}}}));
  const input = screen.getByRole('textbox');
  fireEvent.change(input,{target:{value:'/clear'}});
  await act(async()=>{fireEvent.keyDown(input,{key:'Enter'});});
  expect(fresh).toHaveBeenCalledWith({modelId:model.id,modelName:model.name});
  expect(send).not.toHaveBeenCalled(); expect(remove).not.toHaveBeenCalled();
  expect(screen.getByText(/previous chat is saved in history/)).toBeTruthy();
});

it('offers a verified vision model and completes file mentions with the keyboard', async () => {
  const vision = {...model,id:'ollama:gemma3:4b',name:'Gemma 3 4B',vision:true};
  const load = vi.spyOn(api,'engineLoad').mockResolvedValue(undefined);
  const send = vi.spyOn(api,'chatSend');
  render(createElement(Chat, {models:[model,vision],os:'macos',onDiscover:()=>{},onLibrary:()=>{},chatWithFilesEnabled:true,fixture:{files:{installed:true,available:true,documents:[{id:'img',name:'test image.png',kind:'png',pages:1,image:true,sizeBytes:1000,tokenEstimate:768}],warnings:[],error:null,progress:null},state:{...initialState(0),engine:{kind:'ready',modelId:model.id,modelName:model.name,device:'gpu',gpuExpected:true,readyAt:0}}}}));
  const input = screen.getByRole('textbox') as HTMLTextAreaElement;
  fireEvent.change(input,{target:{value:'Describe @test'}});
  expect(screen.getByRole('listbox')).toBeTruthy();
  fireEvent.keyDown(input,{key:'Tab'});
  expect(input.value).toBe('Describe @"test image.png" ');
  expect(screen.getByRole('button',{name:'Send'}).hasAttribute('disabled')).toBe(true);
  await act(async()=>{fireEvent.keyDown(input,{key:'Enter'});});
  expect(send).not.toHaveBeenCalled();
  await act(async()=>{fireEvent.click(screen.getByRole('button',{name:'Use Gemma 3 4B'}));});
  expect(load).toHaveBeenCalledWith('ollama:gemma3:4b');
});

it('does not restore a /model command as the new model draft', async () => {
  const other = {...model,id:'ollama:other',name:'Other local model'};
  vi.spyOn(api,'engineLoad').mockResolvedValue(undefined);
  const draftSet = vi.spyOn(api,'draftSet').mockResolvedValue(undefined);
  render(createElement(Chat,{models:[model,other],os:'macos',onDiscover:()=>{},onLibrary:()=>{},fixture:{state:{...initialState(0),engine:{kind:'ready',modelId:model.id,modelName:model.name,device:'gpu',gpuExpected:true,readyAt:0}}}}));
  const input=screen.getByRole('textbox');
  fireEvent.change(input,{target:{value:'/model Other local model'}});
  await act(async()=>{fireEvent.keyDown(input,{key:'Enter'});});
  expect(draftSet).toHaveBeenCalledWith(other.id,'');
  expect((input as HTMLTextAreaElement).value).toBe('');
});

it('gates history and model switches while a send is awaiting native acceptance', async () => {
  const chat={id:'pending-chat',modelId:model.id,modelName:model.name,messages:[],createdAt:'',updatedAt:'',generating:false};
  let resolve:(value:{chat:typeof chat;messageId:string})=>void=()=>{};
  vi.spyOn(api,'chatSend').mockImplementation(()=>new Promise(r=>{resolve=r;}));
  vi.spyOn(api,'sessionSetActive').mockResolvedValue(undefined);
  render(createElement(Chat,{models:[model],os:'macos',onDiscover:()=>{},onLibrary:()=>{},chatThreadsEnabled:true,fixture:{threadCatalog:[chat],state:{...initialState(0),engine:{kind:'ready',modelId:model.id,modelName:model.name,device:'gpu',gpuExpected:true,readyAt:0}}}}));
  const input=screen.getByRole('textbox');
  fireEvent.change(input,{target:{value:'Please answer'}});
  await act(async()=>{fireEvent.click(screen.getByRole('button',{name:'Send'}));});
  expect(screen.getByRole('button',{name:'New chat'}).hasAttribute('disabled')).toBe(true);
  expect(document.querySelector('.chat-threads-header .chip')?.hasAttribute('disabled')).toBe(true);
  expect(input.hasAttribute('disabled')).toBe(true);
  await act(async()=>{resolve({chat,messageId:'a1'});});
});

async function storedChatWithFiles() {
  const chat = {id:'saved-chat',modelId:model.id,modelName:model.name,messages:[{id:'u1',role:'user' as const,text:'Question with attachments',complete:true,stopped:false}],createdAt:'',updatedAt:'',generating:false};
  vi.spyOn(api,'chatsLaunch').mockResolvedValue({chats:[chat],drafts:{},session:{cleanShutdown:true,hasRunBefore:true,lastChatId:chat.id,activeModelId:model.id,firstLoadNarrated:true},unexpectedClose:false,interruptedChatIds:[]});
  vi.spyOn(api,'engineStatus').mockResolvedValue({engine:'local',state:'ready',modelId:model.id,modelName:model.name,device:'gpu',gpuExpected:true});
  vi.spyOn(api,'onEngineEvent').mockResolvedValue(()=>{});
  vi.spyOn(fileApi,'status').mockResolvedValue({enabled:true,installed:true,available:true,modelBytes:0});
  const readFiles=vi.spyOn(fileApi,'view').mockResolvedValue({documents:[{id:'notes',name:'notes.txt',kind:'txt',pages:1}],warnings:[]});
  await act(async()=>{render(createElement(Chat,{models:[model],os:'macos',onDiscover:()=>{},onLibrary:()=>{},chatWithFilesEnabled:true}));});
  await waitFor(()=>expect(screen.getByTitle('Reference notes.txt')).toBeTruthy());
  fireEvent.click(document.querySelector('.composer-note button')!);
  return {chat,readFiles};
}

it('waits for deletion and restores attachment data before reopening the chat', async () => {
  const {chat,readFiles}=await storedChatWithFiles();
  let deleted:()=>void=()=>{};
  vi.spyOn(api,'chatDelete').mockImplementation(()=>new Promise(resolve=>{deleted=()=>resolve(chat);}));
  let restored:()=>void=()=>{};
  vi.spyOn(api,'chatRestore').mockImplementation(()=>new Promise(resolve=>{restored=resolve;}));
  await act(async()=>{fireEvent.click(screen.getByRole('button',{name:'Delete this chat'}));});
  expect(screen.getByText('Question with attachments')).toBeTruthy();
  expect(screen.queryByRole('button',{name:'Undo'})).toBeNull();
  expect(screen.getByRole('button',{name:'Delete this chat'}).hasAttribute('disabled')).toBe(true);
  await act(async()=>{deleted();});
  expect(screen.queryByText('Question with attachments')).toBeNull();
  await act(async()=>{fireEvent.click(screen.getByRole('button',{name:'Undo'}));});
  expect(readFiles).toHaveBeenCalledTimes(1);
  expect(screen.queryByText('Question with attachments')).toBeNull();
  await act(async()=>{restored();});
  await waitFor(()=>expect(readFiles).toHaveBeenCalledTimes(2));
  expect(screen.getByText('Question with attachments')).toBeTruthy();
  expect(screen.getByTitle('Reference notes.txt')).toBeTruthy();
});

it('keeps chat and Undo available when deletion or restoration fails', async () => {
  const {chat}=await storedChatWithFiles();
  const remove=vi.spyOn(api,'chatDelete').mockRejectedValueOnce(new Error('disk is busy')).mockResolvedValue(chat);
  await act(async()=>{fireEvent.click(screen.getByRole('button',{name:'Delete this chat'}));});
  expect(screen.getByRole('alert').textContent).toContain('Could not delete chat: disk is busy');
  expect(screen.getByText('Question with attachments')).toBeTruthy();
  expect(screen.queryByRole('button',{name:'Undo'})).toBeNull();
  await act(async()=>{fireEvent.click(screen.getByRole('button',{name:'Delete this chat'}));});
  expect(remove).toHaveBeenCalledTimes(2);
  const restore=vi.spyOn(api,'chatRestore').mockRejectedValueOnce(new Error('could not restore files')).mockResolvedValue(undefined);
  await act(async()=>{fireEvent.click(screen.getByRole('button',{name:'Undo'}));});
  expect(screen.getByRole('alert').textContent).toContain('Could not restore chat: could not restore files');
  expect(screen.queryByText('Question with attachments')).toBeNull();
  expect(screen.getByRole('button',{name:'Undo'}).hasAttribute('disabled')).toBe(false);
  await act(async()=>{fireEvent.click(screen.getByRole('button',{name:'Undo'}));});
  expect(restore).toHaveBeenCalledTimes(2);
  expect(screen.getByText('Question with attachments')).toBeTruthy();
});
it('does not recall a previous message while the composer is disabled', () => {
  const chat={id:'held-chat',modelId:model.id,modelName:model.name,messages:[{id:'u1',role:'user' as const,text:'Previous question',complete:true,stopped:false}],createdAt:'',updatedAt:'',generating:false};
  render(createElement(Chat,{models:[model],os:'macos',onDiscover:()=>{},onLibrary:()=>{},fixture:{state:{...initialState(0),chat,engine:{kind:'idle'}}}}));
  const input=screen.getByRole('textbox') as HTMLTextAreaElement;
  expect(input.disabled).toBe(true);
  const reactPropsKey=Object.keys(input).find(key=>key.startsWith('__reactProps'))!;
  const handler=(input as any)[reactPropsKey].onKeyDown;
  act(()=>handler({key:'ArrowUp',nativeEvent:{isComposing:false},preventDefault:vi.fn()}));
  expect(screen.queryByText(/Editing your previous message/)).toBeNull();
});

it('keeps an attached image visible and blocks text-only sends until a vision model is selected', async () => {
  const send = vi.spyOn(api, 'chatSend');
  render(createElement(Chat, {models:[model],os:'macos',onDiscover:()=>{},onLibrary:()=>{},chatWithFilesEnabled:true,fixture:{files:{installed:true,available:true,documents:[{id:'img',name:'picture.png',kind:'png',pages:1,image:true}],warnings:[],error:null,progress:null},state:{...initialState(0),engine:{kind:'ready',modelId:model.id,modelName:model.name,device:'gpu',gpuExpected:true,readyAt:0}}}}));
  fireEvent.change(screen.getByRole('textbox'),{target:{value:'Write a short greeting'}});
  expect(screen.getByRole('button',{name:'Send'}).hasAttribute('disabled')).toBe(true);
  expect(screen.getByText('Not sent. Choose a vision model to include this image.')).toBeTruthy();
  await act(async()=>{fireEvent.click(screen.getByRole('button',{name:'Send'}));});
  expect(send).not.toHaveBeenCalled();
});

it('keeps file chips visible above the prompt with an inline attachment menu in the same card', () => {
  render(createElement(Chat, {models:[model],os:'macos',onDiscover:()=>{},onLibrary:()=>{},chatWithFilesEnabled:true,fixture:{files:{installed:true,available:true,documents:[{id:'n',name:'notes.txt',kind:'txt',pages:1,sizeBytes:1024}],warnings:[],error:null,progress:null},state:{...initialState(0),engine:{kind:'ready',modelId:model.id,modelName:model.name,device:'gpu',gpuExpected:true,readyAt:0}}}}));
  const input=screen.getByRole('textbox');
  const chip=screen.getByRole('button',{name:'Remove notes.txt'});
  const trigger=screen.getByRole('button',{name:'Add attachment'});
  expect(chip.closest('.composer-card')).toBe(input.closest('.composer-card'));
  expect(trigger.closest('.composer-inner')).toBe(input.parentElement);
  expect(chip.compareDocumentPosition(input) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  expect(chip.closest('details')).toBeNull();
  fireEvent.keyDown(trigger,{key:'ArrowUp'});
  expect(document.activeElement).toBe(screen.getByRole('menuitem',{name:'Paste text as file'}));
  fireEvent.keyDown(document.activeElement!,{key:'Escape'});
  expect(document.activeElement).toBe(trigger);
});

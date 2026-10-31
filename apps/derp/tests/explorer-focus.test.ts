import {test,expect,mock} from 'bun:test'
import {pathToFileURL} from 'node:url'
const copy=process.env.DERP_TEST_REFERENCE
if(!copy)throw new Error('Dedicated copied reference required')
for(const [name,exports] of [
 ['/src/lib/ui/scroll-affects-element.ts',{scrollAffectsElement:()=>false}],
 ['/src/features/explorer/virtual-directory-scroll.ts',{registerVirtualFileScroller:()=>()=>{}}],
 ['/src/features/explorer/thumbnail-warmup.ts',{mountThumbnailWarmup:()=>()=>{}}],
] as const)mock.module(pathToFileURL(copy+name).href,()=>exports)
const {directoryViewport}=await import(pathToFileURL(copy+'/src/features/explorer/virtual-directory-binding.ts').href)
function setup(kind:'detached'|'input'|'editor'|'row'|'body'|'nav'|'none',dialog=false){
 const prior={window:globalThis.window,document:globalThis.document,requestAnimationFrame:globalThis.requestAnimationFrame,cancelAnimationFrame:globalThis.cancelAnimationFrame,ResizeObserver:globalThis.ResizeObserver}
 const body={isConnected:true},nav={isConnected:true};let focused=0,done=0
 const document={body,activeElement:kind==='none'?null:kind==='body'?body:kind==='nav'?nav:{isConnected:kind!=='detached',kind},querySelector:()=>dialog?{}:null,addEventListener(){},removeEventListener(){}}
 const row={isConnected:true,focus(){focused++;document.activeElement=row as any}}
 const element={isConnected:true,tabIndex:0,querySelector:()=>row,closest:()=>nav,focus(){focused++;document.activeElement=element as any},addEventListener(){},removeEventListener(){}}
 const callbacks:FrameRequestCallback[]=[]
 Object.assign(globalThis,{window:{addEventListener(){},removeEventListener(){}},document,requestAnimationFrame:(f:FrameRequestCallback)=>{callbacks.push(f);return callbacks.length},cancelAnimationFrame(){},ResizeObserver:class{observe(){}disconnect(){}}})
 const state={focusOnLoad:true,onFocused:()=>done++}
 const lifetime={measure:()=>({schedule(){}})}
 const view=directoryViewport(element as any,()=>state as any,lifetime as any)
 return {element,row,view,flush:()=>callbacks[0](0),focused:()=>focused,done:()=>done,restore:()=>Object.assign(globalThis,prior)}
}
test('navigation repairs a detached old row with public connected-row focus',()=>{
 const s=setup('detached');try{s.flush();expect(s.focused()).toBe(1);expect(s.done()).toBe(1);s.view.update();expect(s.focused()).toBe(1)}finally{s.view.dispose();s.restore()}
})
test('connected editors and intentional row focus are preserved',()=>{
 for(const kind of ['input','editor','row'] as const){const s=setup(kind);try{s.flush();expect(s.focused()).toBe(0);expect(s.done()).toBe(1)}finally{s.view.dispose();s.restore()}}
})
test('body and navigation focus retain the existing listing handoff',()=>{
 for(const kind of ['body','nav'] as const){const s=setup(kind);try{s.flush();expect(s.focused()).toBe(1)}finally{s.view.dispose();s.restore()}}
})
test('live dialogs, detached binding and late disposed callbacks never steal focus',()=>{
 const dialog=setup('detached',true);try{dialog.flush();expect(dialog.focused()).toBe(0)}finally{dialog.view.dispose();dialog.restore()}
 const detached=setup('detached');try{detached.element.isConnected=false;detached.flush();expect(detached.focused()).toBe(0);expect(detached.done()).toBe(0)}finally{detached.view.dispose();detached.restore()}
 const disposed=setup('detached');try{disposed.view.dispose();disposed.flush();expect(disposed.focused()).toBe(0);expect(disposed.done()).toBe(0)}finally{disposed.restore()}
})

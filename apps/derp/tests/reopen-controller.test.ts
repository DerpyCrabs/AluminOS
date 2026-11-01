// Source-only lifetime isolation: real controller body/history/shortcuts/Effectweb
// renderer; query/media/picker services are inert. This is not a native focus test.
import {test,expect} from 'bun:test'
import {readFileSync} from 'node:fs'
import {createHash} from 'node:crypto'
import {pathToFileURL} from 'node:url'
const root=process.env.DERP_LAUNCH_REFERENCE
if(!root)throw Error('Authenticated fresh66 source required')
const load=(name:string)=>import(pathToFileURL(root+'/'+name).href)
const pins={
 'src/desktop/DesktopPage.tsx':'4f0a81352affab4148ca7a291dc60e8f54458b467fefa81acb26f43e25243b73',
 'src/desktop/aluminos-native-shortcuts.ts':'de606df25f80705988a6c660297a8005415c316025e3130a025d5033e702d326',
 'src/desktop/operations.ts':'f52add84f4d762cbf554e5e40e7e46489dd14d40956b393f01b5eca5529d8fa3',
 'src/lib/browser/browser-history.ts':'9fc014695a5d4a0eb6e0871ef235de09569893814a381a7e3122346e494476c6',
 'src/lib/browser/url-state-actions.ts':'463f8d682daafc6714d0c364ce9709ba737524795135bd0a5e0d7b84393c52fc',
 'node_modules/effectweb/dist/component.js':'ff75f19c10f2ba892fd53a90585ae28408bc5fb7e887cf038f5874806e01f9d5',
}
for(const [name,pin]of Object.entries(pins))if(createHash('sha256').update(readFileSync(root+'/'+name)).digest('hex')!==pin)throw Error('Source pin mismatch: '+name)
const {Window}=await load('node_modules/happy-dom/lib/index.js')
const window=new Window({url:'https://aluminos.test/desktop?mode=browser&dir='})
for(const key of ['window','document','history','location','CustomEvent','HTMLElement','Node','Element','Event','KeyboardEvent','MutationObserver'])(globalThis as any)[key]=key==='window'?window:(window as any)[key]
const {modelOwner,controllerView,view,mount}=await load('node_modules/effectweb/dist/index.js')
const {Effect}=await load('node_modules/effect/dist/index.js')
const {browserHistory,createBrowserHistoryLifetime,navigateSearchParams}=await load('src/lib/browser/browser-history.ts')
const {applyPathMutationToUrl}=await load('src/lib/browser/url-state-actions.ts')
const {registerDesktopShortcuts}=await load('src/desktop/aluminos-native-shortcuts.ts')
const {runDesktopOperation}=await load('src/desktop/operations.ts')
const source=readFileSync(root+'/src/desktop/DesktopPage.tsx','utf8')
const start=source.indexOf('function desktopController() {'),end=source.indexOf('\nexport const DesktopPage',start)
if(start<0||end<start)throw Error('Controller extraction failed')
const tick=()=>new Promise(resolve=>setTimeout(resolve,0))
test('actual controller retains shortcut through rename URL/status updates until explicit unmount',async()=>{
 let mutation:any,calls=0,disposals=0
 ;(window as any).derpDesktop={openResolved:()=>{},openRoot:async()=>{},reopenClosed:async()=>{calls++},ready:async()=>{},onOpen:()=>()=>{},onBeforeClose:()=>()=>{}}
 const names={modelOwner,Effect,browserHistory,navigateSearchParams,applyPathMutationToUrl,registerDesktopShortcuts,runDesktopOperation,
  createDesktopMediaFocus:()=>({dispose(){}}),getPlaybackSession:()=>({}),
  createPicker:()=>{const owner=modelOwner({});return {source:owner.source,receive(){},dispose(){owner.dispose()}}},
  observeQuery:()=>({select(){}}),queryCache:{},configQuery:{},settingsQuery:{},available:()=>true,
  flushDesktopClose:()=>Effect.void,fileJobs:{refresh(){}},parentPath:(path:string)=>path.split('/').slice(0,-1).join('/'),
  subscribeAdminEvents:(callback:any)=>{mutation=callback;return ()=>{disposals++}}}
 let body=source.slice(start,end)
 if(process.env.DERP_CONTROLLER_MUTANT==='dispose-shortcut-on-rename')body=body.replace('subscribeAdminEvents(applyPathMutationToUrl)','subscribeAdminEvents((mutation) => { stops[0](); applyPathMutationToUrl(mutation) })')
 const js=new Bun.Transpiler({loader:'ts'}).transformSync(body)
 const factory=new Function(...Object.keys(names),js+';return desktopController')(...Object.values(names))
 const lifetime=createBrowserHistoryLifetime()
 const page=controllerView({controller:factory},view((model:any)=>model.location.search+' '+JSON.stringify(model.status)))
 const mounted=mount(window.document.body,page,{})
 const key=(target:any=window.document.body)=>target.dispatchEvent(new window.KeyboardEvent('keydown',{key:'T',ctrlKey:true,shiftKey:true,bubbles:true,cancelable:true}))
 try{
  await tick();key();await tick();expect(calls).toBe(1)
  mutation({type:'path-moved',oldPath:'arm-notes.txt',newPath:'renamed.txt'})
  window.dispatchEvent(new window.CustomEvent('desktop-operation',{detail:{pending:true}}))
  window.dispatchEvent(new window.CustomEvent('desktop-operation',{detail:{pending:false}}))
  await tick();key();await tick();expect(calls).toBe(2);expect(disposals).toBe(0)
  navigateSearchParams({viewing:'arm-notes.txt'},'replace')
  mutation({type:'path-moved',oldPath:'arm-notes.txt',newPath:'renamed.txt'})
  await tick();expect(window.document.body.textContent).toContain('viewing=renamed.txt');key();await tick();expect(calls).toBe(3);expect(disposals).toBe(0)
  // A detached target does not reach Window in this DOM model despite a live
  // controller. This separates possible causes; it does not diagnose the guest.
  const input=window.document.createElement('input');key(input);await tick();expect(calls).toBe(3)
 }finally{mounted.dispose();lifetime.dispose()}
 key();await tick();expect(calls).toBe(3);expect(disposals).toBe(1)
})

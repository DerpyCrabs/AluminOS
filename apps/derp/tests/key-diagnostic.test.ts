import {test,expect} from 'bun:test'
import {readFileSync} from 'node:fs'
import vm from 'node:vm'
const source=readFileSync(new URL('./fixtures/key-diagnostic.ts',import.meta.url),'utf8')
const transpiler=new Bun.Transpiler({loader:'ts',target:'browser'})
const script=transpiler.transformSync(source).replaceAll('export ','')
function context(){const node=Object.freeze({nodeName:'TR',isConnected:false,id:'old',getAttribute:()=>null});const realm=vm.createContext({document:Object.freeze({activeElement:node})});vm.runInContext(script,realm);return realm}
function snapshot(realm:any){try{realm.keySnapshot()}catch(error){return JSON.parse(String(error).slice('DERP-KEY-SNAPSHOT '.length))}}
test('existing boundary records scalar target identity before guards without retaining or editing the node',()=>{
 const realm=context(),node=Object.freeze({nodeName:'TD',isConnected:false})
 realm.recordKey(Object.freeze({key:'v',ctrlKey:true,altKey:false,metaKey:false,shiftKey:false,target:node,defaultPrevented:true}))
 const value=snapshot(realm);expect(value.rows).toEqual([['v',true,false,false,false,'TD',false,true]]);expect(value.active).toEqual(['TR',false,'old',null]);expect(Object.isFrozen(node)).toBe(true)
})
test('missing Window events stay empty; full traces explicitly overflow',()=>{
 const realm=context();expect(snapshot(realm).rows).toEqual([])
 for(let n=0;n<17;n++)realm.recordKey({key:'x'.repeat(100),target:null})
 const value=snapshot(realm);expect(value.rows.length).toBe(16);expect(value.rows[0][0].length).toBe(32);expect(value.overflow).toBe(true)
})

test('the actually patched existing Window listener records before its guards and disposes',async()=>{
 const copy=process.env.DERP_KEY_REFERENCE
 if(!copy)throw new Error('Dedicated copied key diagnostic required')
 const {pathToFileURL}=await import('node:url')
 const {registerDesktopShortcuts}=await import(pathToFileURL(copy+'/src/desktop/aluminos-native-shortcuts.ts').href)
 const {keySnapshot}=await import(pathToFileURL(copy+'/src/desktop/aluminos-key-diagnostic.ts').href)
 const priorWindow=globalThis.window,priorDocument=globalThis.document,target=new EventTarget()
 ;(globalThis as any).window=target;(globalThis as any).document=Object.freeze({activeElement:null})
 const bridge=Object.freeze({openResolved:async()=>{},close:()=>{throw Error('must not close')}})
 const properties=Object.getOwnPropertyDescriptors(bridge)
 const dispose=registerDesktopShortcuts(bridge,target)
 const key=()=>target.dispatchEvent(Object.assign(new Event('keydown',{cancelable:true}),{key:'v',ctrlKey:true,altKey:false,metaKey:false,shiftKey:false}))
 const snapshot=()=>{try{keySnapshot()}catch(error){return JSON.parse(String(error).slice('DERP-KEY-SNAPSHOT '.length))}}
 try{
  key();expect(snapshot().rows[0]).toEqual(['v',true,false,false,false,null,false,false])
  dispose();key();expect(snapshot().rows.length).toBe(1)
  expect(Object.getOwnPropertyDescriptors(bridge)).toEqual(properties)
 }finally{dispose();(globalThis as any).window=priorWindow;(globalThis as any).document=priorDocument}
})

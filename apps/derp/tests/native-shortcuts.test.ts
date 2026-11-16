import { test, expect } from 'bun:test'
import { pathToFileURL } from 'node:url'
const source=process.env.DERP_TEST_REFERENCE
if(!source)throw new Error('Dedicated reference required')
const {registerDesktopShortcuts}=await import(pathToFileURL(source+'/src/desktop/aluminos-native-shortcuts.ts').href)
const {acquireDesktopOperations}=await import(pathToFileURL(source+'/src/desktop/operations.ts').href)
function acquire(target: EventTarget) {
  Object.assign(target,{document:{createEvent(){
    const event=new Event('desktop-operation')
    return Object.assign(event,{initCustomEvent(_name:string,_bubbles:boolean,_cancelable:boolean,detail:unknown){Object.defineProperty(event,'detail',{value:detail})}})
  }}})
  return acquireDesktopOperations(target)
}
function key(target:EventTarget,name:string,options:Record<string,boolean>={}) {
  const event=Object.assign(new Event('keydown',{cancelable:true}),{key:name,ctrlKey:true,altKey:false,metaKey:false,shiftKey:false,...options})
  target.dispatchEvent(event);return event
}
function finished(target:EventTarget):Promise<{pending:boolean,error?:string}> {
  return new Promise(resolve=>{
    const listener=(event:Event)=>{const detail=(event as CustomEvent).detail;if(!detail.pending){target.removeEventListener('desktop-operation',listener);resolve(detail)}}
    target.addEventListener('desktop-operation',listener)
  })
}
test('native close/root/reopen shortcuts use the existing Effect operation path and dispose cleanly',async()=>{
  const prior=globalThis.window;const target=new EventTarget();(globalThis as any).window=target
  const operations=acquire(target)
  const calls:string[]=[]
  const dispose=registerDesktopShortcuts({openResolved:async()=>{},close:()=>{calls.push('close')},openRoot:async()=>{calls.push('root')},reopenClosed:async()=>{calls.push('reopen')}},target)
  try {
    for(const [name,shift,expected] of [['w',false,'close'],['n',false,'root'],['t',true,'reopen']] as const){
      const done=finished(target);expect(key(target,name,{shiftKey:shift}).defaultPrevented).toBe(true);expect((await done).error).toBeUndefined();expect(calls.at(-1)).toBe(expected)
    }
    expect(key(target,'w',{altKey:true}).defaultPrevented).toBe(false)
    expect(key(target,'w',{ctrlKey:false}).defaultPrevented).toBe(false)
    dispose();expect(key(target,'w').defaultPrevented).toBe(false);expect(calls).toEqual(['close','root','reopen'])
  }finally{dispose();operations.dispose();(globalThis as any).window=prior}
})
test('native rejection is visible and a later close can retry',async()=>{
  const prior=globalThis.window;const target=new EventTarget();(globalThis as any).window=target;const operations=acquire(target);let reject=true
  const dispose=registerDesktopShortcuts({openResolved:async()=>{},close:()=>reject?Promise.reject(new Error('flush failed')):Promise.resolve()},target)
  try {
    let done=finished(target);key(target,'w');expect((await done).error).toBe('flush failed')
    reject=false;done=finished(target);key(target,'w');expect((await done).error).toBeUndefined()
  }finally{dispose();operations.dispose();(globalThis as any).window=prior}
})
test('legacy Qt shortcuts and unsupported reopen are left to their existing owner',()=>{
  const target=new EventTarget();let calls=0
  let dispose=registerDesktopShortcuts({close:()=>{calls++}},target);expect(key(target,'w').defaultPrevented).toBe(false);dispose()
  dispose=registerDesktopShortcuts({openResolved:async()=>{},close:()=>{calls++}},target);expect(key(target,'t',{shiftKey:true}).defaultPrevented).toBe(false);dispose();expect(calls).toBe(0)
})

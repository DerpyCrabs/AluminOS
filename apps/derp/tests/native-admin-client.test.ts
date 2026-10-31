import {test,expect} from 'bun:test'
import {pathToFileURL} from 'node:url'
const root=process.env.DERP_TEST_REFERENCE
if(!root)throw new Error('dedicated copied app required')
test('actual copied client chooses native capability before worker and never falls back on rejection',async()=>{
 let worker=0,source=0,callbacks:any,subscribe=0,unsub=0
 const window=new EventTarget(),document=new EventTarget() as EventTarget&{hidden:boolean};document.hidden=false
 const bridge=Object.freeze({
  onAdminFeed(fn:any){callbacks=fn;return()=>{}},
  feedSubscribe(){if(++subscribe===1)throw new RangeError('native capacity');return {channel:'10',subscription:'20'}},
  feedUnsubscribe(){unsub++;return true},feedOnline(){return true},feedDisconnected(){return true},feedResync(){return true},feedDrain(){return true},feedPublish(){return true},
 })
 Object.defineProperty(window,'derpDesktop',{value:bridge,writable:false,configurable:false})
 Object.assign(globalThis,{window,document,SharedWorker:class{constructor(){worker++;throw new Error('forbidden fallback')}},EventSource:class{constructor(){source++;throw new Error('unneeded transport')}}})
 const {subscribeSseAdmin}=await import(pathToFileURL(root+'/src/lib/api/sse-shared-worker-client.ts').href+'?native-client')
 let failed=0,received=0
 expect(()=>subscribeSseAdmin(()=>{failed++})).toThrow('native capacity')
 const a=subscribeSseAdmin(()=>{received++}),b=subscribeSseAdmin(()=>{received++})
 callbacks({kind:'data',channel:'10',epoch:'20',data:{type:'connected'}})
 expect(failed).toBe(0);expect(received).toBe(2);expect(worker).toBe(0);expect(source).toBe(0)
 a();expect(unsub).toBe(0);b();b();expect(unsub).toBe(1)
 expect(Object.isFrozen(bridge)).toBe(true)
})

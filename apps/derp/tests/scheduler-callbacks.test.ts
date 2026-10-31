import {test,expect} from 'bun:test'
import {readFileSync} from 'node:fs'
import vm from 'node:vm'
const copy=process.env.DERP_SCHEDULER_COPY
if(!copy)throw new Error('Dedicated diagnostic source copy required')
const source=readFileSync(`${copy}/node_modules/effect/dist/Scheduler.js`,'utf8')
test('identity variant passes the original dispatcher callback to the original timer',()=>{
 const callbacks:Function[]=[]
 const context={Context:{Reference:()=>({})},setTimeout(f:Function,delay:number){expect(delay).toBe(0);callbacks.push(f);return callbacks.length},clearTimeout(){},globalThis:undefined} as any
 delete context.globalThis
 const script=source.replace('import * as Context from "./Context.js";','').replaceAll('export ','')
 const realm=vm.createContext(context)
 vm.runInContext(script,realm)
 const scheduler=vm.runInContext('new MixedScheduler()',realm)
 const dispatcher=scheduler.makeDispatcher();let called=0
 dispatcher.scheduleTask(()=>called++,0)
 expect(callbacks.length).toBe(1);expect(callbacks[0]).toBe(dispatcher.afterScheduled);expect(called).toBe(0)
 callbacks[0]();expect(called).toBe(1)
 const phases=context.__derpEffectTrace.rows.map((row:any[])=>row[0])
 expect(phases).toEqual(['dispatch-enqueue','dispatch-arm','dispatch-armed','dispatch-fire','dispatch-drain','fiber-resume','fiber-return'])
 expect(context.__derpEffectTrace.overflow).toBe(false)
})

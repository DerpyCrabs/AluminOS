import {test,expect} from 'bun:test'
import {readFileSync} from 'node:fs'
import vm from 'node:vm'
const source=readFileSync(new URL('./fixtures/scheduler-snapshot.js',import.meta.url),'utf8')
test('explicit snapshot has no DOM, timer, observer or native object mutations',()=>{
 const bridge=Object.freeze({onBeforeClose(){throw new Error('forbidden new registration')}})
 const rows=[['timeout-admit',1,0],['timeout-fire',1,0],['timeout-admit',4,0],['micro-admit',5,0],['micro-cancel',5,0],['dispatch-arm',7,0]]
 const context={window:Object.freeze({derpDesktop:bridge}),__derpEffectTrace:{rows,overflow:false},setTimeout(){throw new Error('forbidden timer')},document:new Proxy({},{get(){throw new Error('forbidden DOM')}})} as any
 vm.runInNewContext(source,context);expect(context.schedulerSnapshot).toBeFunction();expect(rows.length).toBe(6)
 let message='';try{context.schedulerSnapshot()}catch(error){message=String(error)}
 expect(message.startsWith('DERP-SCHED-SNAPSHOT ')).toBe(true)
 const result=JSON.parse(message.slice('DERP-SCHED-SNAPSHOT '.length));expect(result.timers).toEqual([4]);expect(result.dispatchers).toEqual([7]);expect(result.count).toBe(6)
 expect(rows.length).toBe(6);expect(Object.isFrozen(bridge)).toBe(true)
})
test('definition alone does not read globals or install callbacks',()=>{
 vm.runInNewContext(source,{window:new Proxy({},{get(){throw new Error('forbidden native read')}}),document:new Proxy({},{get(){throw new Error('forbidden DOM')}})})
})

test('incomplete pending-ID sets explicitly poison a bounded snapshot',()=>{
 const rows=Array.from({length:33},(_,i)=>['timeout-admit',i+1,0])
 const context={__derpEffectTrace:{rows,overflow:false}} as any
 vm.runInNewContext(source,context)
 let message='';try{context.schedulerSnapshot()}catch(error){message=String(error)}
 const result=JSON.parse(message.slice('DERP-SCHED-SNAPSHOT '.length))
 expect(result.timers.length).toBe(32);expect(result.overflow).toBe(true)
})

test('unobserved timer callbacks are explicit rather than an empty-queue claim',()=>{
 const context={__derpEffectTrace:{rows:[],overflow:false,timerCallbacksObserved:false}} as any
 vm.runInNewContext(source,context)
 let message='';try{context.schedulerSnapshot()}catch(error){message=String(error)}
 const result=JSON.parse(message.slice('DERP-SCHED-SNAPSHOT '.length))
 expect(result.timerCallbacksObserved).toBe(false)
})

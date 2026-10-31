// The existing createAdminStream acquire/use/release and retry algorithm, with
// explicit completion of its real Effect fiber before native drain is requested.
import { Effect, Schedule, Schema } from 'effect'
import { sseEventSchema, type SseEventPayload } from './sse-protocol'
export function createNativeAdminStream(onData:(data:SseEventPayload)=>void,onDisconnected:()=>void) {
  type Run={interrupt?:()=>void;done:Promise<void>;stopping:boolean}
  let running:Run|undefined
  const stream=Effect.suspend(()=>{
    let retryCount=0
    const connection=Effect.acquireUseRelease(
      Effect.sync(()=>new EventSource('/api/events/stream')),
      source=>Effect.callback<never,'Disconnected'>(resume=>{
        source.onmessage=event=>{
          let decoded
          try {decoded=Schema.decodeUnknownExit(sseEventSchema)(JSON.parse(event.data))}catch{return}
          if(decoded._tag==='Failure')return
          retryCount=0
          // Native Capacity/lifecycle errors must remain observable to the
          // sharing adapter, never swallowed as malformed host JSON.
          onData(decoded.value)
        }
        source.onerror=()=>resume(Effect.fail('Disconnected'))
      }),
      source=>Effect.sync(()=>{
        source.onmessage=null;source.onerror=null;source.close();onDisconnected()
      }),
    )
    return Effect.retry(connection,{schedule:Schedule.forever.pipe(
      Schedule.modifyDelay(()=>Effect.sync(()=>Math.min(5000*2**retryCount++,60000))),
    )})
  })
  return {
    start(){
      if(running)return
      let resolve!:()=>void
      const run:Run={done:new Promise<void>(r=>{resolve=r}),stopping:false}
      running=run
      run.interrupt=Effect.runCallback(stream,{onExit:()=>{if(running===run)running=undefined;resolve()}})
      if(run.stopping)run.interrupt()
    },
    stopAndWait():Promise<void>{
      const run=running
      if(!run)return Promise.resolve()
      run.stopping=true;run.interrupt?.();return run.done
    },
  }
}

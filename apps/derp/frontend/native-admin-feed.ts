// Pure composition over the immutable, UI-only native object. Legacy Qt and
// browsers without the complete optional capability retain their old path.
import type { SseEventPayload } from './sse-protocol'
type Subscription={channel:string;subscription:string}
type Message={kind:'start'|'stop'|'data';channel:string;epoch:string;data?:SseEventPayload}
export interface FeedBridge {
  onAdminFeed(callback:(message:Message)=>void):()=>void
  feedSubscribe(channel?:string):Subscription
  feedUnsubscribe(channel:string,subscription:string):boolean
  feedOnline(channel:string,online:boolean):boolean
  feedDisconnected(channel:string,lease:string):boolean
  feedResync(channel:string,lease:string):boolean
  feedDrain(channel:string,lease:string):boolean
  feedPublish(channel:string,lease:string,data:SseEventPayload):boolean
}
export type Stream={start():void;stopAndWait():Promise<void>}
export type StreamFactory=(data:(data:SseEventPayload)=>void,disconnected:()=>void)=>Stream
export function feedCapability(candidate:unknown):FeedBridge|undefined {
  if(!candidate || typeof candidate!=='object')return
  const object=candidate as Record<string,unknown>
  if(object.onAdminFeed===undefined)return
  for(const name of ['onAdminFeed','feedSubscribe','feedUnsubscribe','feedOnline','feedDisconnected','feedResync','feedDrain','feedPublish'])
    if(typeof object[name]!=='function')throw new TypeError('Incomplete native admin feed capability')
  return candidate as FeedBridge
}
export function createNativeAdminFeed(bridge:FeedBridge,createStream:StreamFactory,dispatch:(data:SseEventPayload)=>void,report:(error:unknown)=>void=error=>console.error('Native admin feed recovery required',error)) {
  let refs=0,channel:string|undefined,subscription:string|undefined,suspended=false,online:boolean|undefined,onlinePending=false
  let producer:{lease:string;stream:Stream}|undefined
  let stopping:{lease:string;done:Promise<void>}|undefined
  const release=()=>{if(channel&&subscription){const id=subscription;bridge.feedUnsubscribe(channel,id);subscription=undefined}}
  const acquire=()=>{
    if(suspended||refs===0)return
    if(!subscription){const result=bridge.feedSubscribe(channel);channel=result.channel;subscription=result.subscription}
    // An earlier failed rollback may still own this exact subscription. Retry
    // the pending update before returning any new reference to the caller.
    if(onlinePending&&online!==undefined&&channel){bridge.feedOnline(channel,online);onlinePending=false}
  }
  const stop=(lease:string)=>{
    if(stopping?.lease===lease)return
    // A queued Start can be superseded before it invokes JS. Native stop token
    // explicitly distinguishes that NeverStarted path; JS never supplies proof.
    const stream=producer?.lease===lease?producer.stream:undefined
    if(producer?.lease===lease)producer=undefined
    const done=stream?stream.stopAndWait():Promise.resolve()
    stopping={lease,done}
    void done.then(()=>{if(channel)bridge.feedDrain(channel,lease);if(stopping?.lease===lease)stopping=undefined}).catch(report)
  }
  // The control callback has document lifetime, including local refs=0 while
  // this producer still serves another window. Native full stop retires it.
  bridge.onAdminFeed(message=>{
    if(message.channel!==channel)return
    if(message.kind==='data'){
      if(message.epoch===subscription&&message.data)dispatch(message.data)
      return
    }
    if(message.kind==='stop'){stop(message.epoch);return}
    if(producer?.lease===message.epoch)return
    if(producer||stopping)throw new Error('Native producer handoff before stream finalizer')
    const lease=message.epoch
    const stream=createStream(data=>{
      if(producer?.lease!==lease||!channel)return
      try {
        if(!bridge.feedPublish(channel,lease,data))void stream.stopAndWait().catch(report)
      }catch(error){
        report(error)
        // Capacity is atomic, not a partially delivered delta. Request bounded
        // native drain/reconnect and a connected+resync-required invalidation.
        // No independent EventSource fallback is allowed with native authority.
        if(error instanceof RangeError)bridge.feedResync(channel,lease)
        else throw error
      }
    },()=>{if(producer?.lease===lease&&channel)bridge.feedDisconnected(channel,lease)})
    producer={lease,stream};stream.start()
  })
  return {
    subscribe(){
      refs++
      try{acquire()}catch(error){
        refs--
        // Subscribe has not returned a release handle. Roll back what it owns;
        // if native release also fails, retain its identity for a later retry.
        if(refs===0)try{release()}catch(cleanup){report(cleanup)}
        throw error
      }
      let active=true
      return ()=>{if(!active)return;if(refs===1)release();refs--;active=false}
    },
    online(value:boolean){online=value;onlinePending=true;if(channel){bridge.feedOnline(channel,value);onlinePending=false}},
    suspend(){suspended=true;release()},
    resume(){suspended=false;acquire()},
  }
}

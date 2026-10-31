import {test,expect} from 'bun:test'
import {pathToFileURL} from 'node:url'
const root=process.env.DERP_TEST_REFERENCE
if(!root)throw new Error('dedicated copied app required')
const {createNativeAdminFeed,feedCapability}=await import(pathToFileURL(root+'/src/lib/api/aluminos-native-feed.ts').href)
function harness(){
  let callback:(m:any)=>void=()=>{},next=0
  const calls:any[]=[];const streams:any[]=[];const messages:any[]=[];const errors:any[]=[]
  let capacity=false
  const bridge=Object.freeze({
    onAdminFeed(fn:any){callback=fn;return()=>{throw new Error('control callback retired too early')}},
    feedSubscribe(channel?:string){calls.push(['subscribe',channel]);return{channel:channel??'18446744073709551000',subscription:String(++next)}},
    feedUnsubscribe(c:string,s:string){calls.push(['unsubscribe',c,s]);return true},
    feedOnline(c:string,v:boolean){calls.push(['online',c,v]);return true},
    feedDisconnected(c:string,l:string){calls.push(['disconnected',c,l]);return true},
    feedPublish(c:string,l:string,d:any){calls.push(['publish',c,l,d]);if(capacity)throw new RangeError('mailbox full');return true},
    feedResync(c:string,l:string){calls.push(['resync',c,l]);return true},
    feedDrain(c:string,l:string){calls.push(['drain',c,l]);return true},
  })
  const descriptors=Object.getOwnPropertyDescriptors(bridge)
  const feed=createNativeAdminFeed(bridge,(data:any,disconnected:any)=>{
    let finish!:()=>void;const done=new Promise<void>(r=>{finish=r})
    const stream={start(){calls.push(['start'])},stopAndWait(){calls.push(['stop']);return done},data,disconnected,finish}
    streams.push(stream);return stream
  },(data:any)=>messages.push(data),(error:any)=>errors.push(error))
  return{feed,bridge,streams,calls,messages,errors,send:(m:any)=>callback(m),capacity(){capacity=true},unchanged(){expect(Object.getOwnPropertyDescriptors(bridge)).toEqual(descriptors)}}
}
const channel='18446744073709551000'
test('frozen native bridge aggregates local refs and preserves control at zero data refs',async()=>{
  const h=harness();const a=h.feed.subscribe(),b=h.feed.subscribe()
  expect(h.calls.filter(c=>c[0]==='subscribe').length).toBe(1)
  h.send({kind:'start',channel,epoch:'9007199254740999'});expect(h.streams.length).toBe(1)
  h.streams[0].data({type:'connected'});expect(h.calls.at(-1)).toEqual(['publish',channel,'9007199254740999',{type:'connected'}])
  a();expect(h.calls.some(c=>c[0]==='unsubscribe')).toBe(false);b();b()
  expect(h.calls.filter(c=>c[0]==='unsubscribe').length).toBe(1)
  h.streams[0].data({type:'files-changed',path:'A'});expect(h.calls.at(-1)[0]).toBe('publish')
  h.send({kind:'stop',channel,epoch:'9007199254740999'});expect(h.calls.at(-1)).toEqual(['stop'])
  expect(h.calls.some(c=>c[0]==='drain')).toBe(false)
  h.streams[0].finish();await Promise.resolve();expect(h.calls.at(-1)).toEqual(['drain',channel,'9007199254740999']);h.unchanged()
})
test('stale recipients and old reconnect callbacks have no new lease authority',async()=>{
  const h=harness();let release=h.feed.subscribe();h.send({kind:'start',channel,epoch:'10'});release();release=h.feed.subscribe()
  h.send({kind:'data',channel,epoch:'1',data:{type:'old'}});expect(h.messages).toEqual([])
  h.send({kind:'data',channel,epoch:'2',data:{type:'connected'}});expect(h.messages).toEqual([{type:'connected'}])
  h.send({kind:'stop',channel,epoch:'10'});h.streams[0].finish();await Promise.resolve()
  h.send({kind:'start',channel,epoch:'11'});const before=h.calls.length
  h.streams[0].data({type:'late'});h.streams[0].disconnected();expect(h.calls.length).toBe(before)
  h.streams[1].disconnected();expect(h.calls.at(-1)).toEqual(['disconnected',channel,'11']);release();h.unchanged()
})
test('stop waits real finalizer and rejects premature handoff; repeated stop is idempotent',async()=>{
  const h=harness();h.feed.subscribe();h.send({kind:'start',channel,epoch:'10'})
  h.send({kind:'stop',channel,epoch:'10'});h.send({kind:'stop',channel,epoch:'10'})
  expect(h.calls.filter(c=>c[0]==='stop').length).toBe(1)
  expect(()=>h.send({kind:'start',channel,epoch:'11'})).toThrow('before stream finalizer')
  h.streams[0].finish();await Promise.resolve();h.send({kind:'start',channel,epoch:'11'});expect(h.streams.length).toBe(2)
})
test('atomic capacity failure is reported and requests native resync without independent fallback',()=>{
  const h=harness();h.feed.subscribe();h.send({kind:'start',channel,epoch:'10'});h.capacity()
  h.streams[0].data({type:'file-renamed',oldPath:'a',newPath:'b'})
  expect(h.errors.length).toBe(1);expect(h.errors[0]).toBeInstanceOf(RangeError)
  expect(h.calls.at(-1)).toEqual(['resync',channel,'10']);expect(h.streams.length).toBe(1)
  h.send({kind:'data',channel,epoch:'1',data:{type:'resync-required'}});expect(h.messages).toEqual([{type:'resync-required'}])
})
test('visibility refs and online transitions preserve subscription identity and pure optional capability',()=>{
  const h=harness();expect(feedCapability(h.bridge)).toBe(h.bridge);expect(feedCapability(Object.freeze({ready(){}}))).toBeUndefined()
  expect(()=>feedCapability(Object.freeze({onAdminFeed(){}}))).toThrow('Incomplete')
  h.feed.subscribe();h.feed.suspend();h.feed.suspend();h.feed.online(false);h.feed.online(true);h.feed.resume()
  expect(h.calls.filter(c=>c[0]==='subscribe')).toEqual([['subscribe',undefined],['subscribe',channel]])
  h.send({kind:'data',channel,epoch:'1',data:{type:'old'}});expect(h.messages).toEqual([])
  h.send({kind:'data',channel,epoch:'2',data:{type:'connected'}});expect(h.messages.length).toBe(1);h.unchanged()
})
test('failed unsubscribe preserves identity so suspension can retry before resuming',()=>{
  let fail=true,unsub=0,subscribe=0
  const bridge={onAdminFeed(){},feedSubscribe(channel?:string){subscribe++;return {channel:channel??'1',subscription:String(subscribe)}},feedUnsubscribe(){unsub++;if(fail)throw new RangeError('queue full');return true}}
  const feed=createNativeAdminFeed(bridge as any,()=>{throw new Error('no start expected')},()=>{})
  feed.subscribe();expect(()=>feed.suspend()).toThrow('queue full')
  fail=false;feed.suspend();expect(unsub).toBe(2);feed.resume();expect(subscribe).toBe(2)
})
test('offline intent before first subscription is applied before queued start dispatch',()=>{
  const h=harness();h.feed.online(false);h.feed.subscribe()
  expect(h.calls.slice(0,2)).toEqual([['subscribe',undefined],['online',channel,false]])
  h.feed.suspend();h.feed.online(true);h.feed.resume()
  expect(h.calls.filter(c=>c[0]==='online')).toEqual([['online',channel,false],['online',channel,true]])
})
test('last subscriber can retry rejected release without leaking its native subscription',()=>{
  let attempts=0
  const bridge={onAdminFeed(){},feedSubscribe(){return {channel:'1',subscription:'2'}},feedUnsubscribe(){if(++attempts===1)throw new RangeError('queue full');return true}}
  const feed=createNativeAdminFeed(bridge as any,()=>{throw new Error('no start expected')},()=>{})
  const release=feed.subscribe();expect(()=>release()).toThrow('queue full');release();release();expect(attempts).toBe(2)
})
test('pending online failure rolls back a new subscription and remains retryable',()=>{
  let fail=true,subscribes=0,releases=0,updates=0
  const bridge={onAdminFeed(){},feedSubscribe(){return {channel:'1',subscription:String(++subscribes)}},feedUnsubscribe(){releases++;return true},feedOnline(){updates++;if(fail)throw new RangeError('producer allocation');return true}}
  const feed=createNativeAdminFeed(bridge as any,()=>{throw new Error('no start expected')},()=>{})
  feed.online(true);expect(()=>feed.subscribe()).toThrow('producer allocation');expect(releases).toBe(1)
  fail=false;const release=feed.subscribe();expect(subscribes).toBe(2);expect(updates).toBe(2);release();expect(releases).toBe(2)
})
test('failed online rollback retains the native identity and retries update without duplicate subscription',()=>{
  let fail=true,subscribes=0,releases=0,updates=0;const errors:any[]=[]
  const bridge={onAdminFeed(){},feedSubscribe(){return {channel:'1',subscription:String(++subscribes)}},feedUnsubscribe(){releases++;if(fail)throw new RangeError('release allocation');return true},feedOnline(){updates++;if(fail)throw new RangeError('producer allocation');return true}}
  const feed=createNativeAdminFeed(bridge as any,()=>{throw new Error('no start expected')},()=>{},(error:any)=>errors.push(error))
  feed.online(true);expect(()=>feed.subscribe()).toThrow('producer allocation');expect(releases).toBe(1);expect(String(errors[0])).toContain('release allocation')
  fail=false;const release=feed.subscribe();expect(subscribes).toBe(1);expect(updates).toBe(2);release();release();expect(releases).toBe(2)
})

import {test,expect} from 'bun:test'
import {pathToFileURL} from 'node:url'
const root=process.env.DERP_TEST_REFERENCE
if(!root)throw new Error('dedicated copied app required')
const {createNativeAdminStream}=await import(pathToFileURL(root+'/src/lib/api/aluminos-native-stream.ts').href)
const sources:FakeSource[]=[]
class FakeSource {
  onmessage:((event:{data:string})=>void)|null=null
  onerror:(()=>void)|null=null
  closed=false
  constructor(readonly url:string){sources.push(this)}
  close(){this.closed=true}
}
Object.defineProperty(globalThis,'EventSource',{value:FakeSource,configurable:true,writable:true})
test('real Effect retry interruption waits finalizer and cancels its delayed reconnect',async()=>{
  sources.length=0;const data:any[]=[];let disconnected=0
  const stream=createNativeAdminStream(d=>data.push(d),()=>{disconnected++})
  stream.start();stream.start();await Bun.sleep(10)
  expect(sources.length).toBe(1);const source=sources[0]
  source.onmessage?.({data:'{"type":"connected"}'});expect(data).toEqual([{type:'connected'}])
  source.onmessage?.({data:'{invalid'});expect(data.length).toBe(1)
  source.onerror?.();await Bun.sleep(10);expect(source.closed).toBe(true)
  await stream.stopAndWait();expect(source.onmessage).toBeNull();expect(source.onerror).toBeNull();expect(disconnected).toBe(1)
  await Bun.sleep(5100);expect(sources.length).toBe(1)
},7000)
test('stop before acquisition completes leaves no active source or callback',async()=>{
  sources.length=0;const stream=createNativeAdminStream(()=>{},()=>{})
  stream.start();await stream.stopAndWait();await Bun.sleep(5)
  expect(sources.every(source=>source.closed&&source.onmessage===null&&source.onerror===null)).toBe(true)
})

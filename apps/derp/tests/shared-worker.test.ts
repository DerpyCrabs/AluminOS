import { test, expect, mock } from 'bun:test'
import { pathToFileURL } from 'node:url'
const source=process.env.DERP_TEST_REFERENCE
if(!source) throw new Error('DERP_TEST_REFERENCE must name the dedicated copied app')
let starts=0,stops=0
mock.module('@/lib/api/sse-reconnect',()=>({createAdminStream:()=>({start(){starts++},stop(){stops++}})}))
const events=new EventTarget()
Object.assign(globalThis,{document:{hidden:false,addEventListener:events.addEventListener.bind(events),removeEventListener:events.removeEventListener.bind(events)},window:new EventTarget()})
test('native unsupported worker uses existing SSE once and preserves diagnostics',async()=>{
  const warnings:unknown[][]=[]
  const prior=console.warn;console.warn=(...values)=>{warnings.push(values)}
  let attempts=0
  Object.assign(globalThis,{SharedWorker:class{constructor(){attempts++;throw new DOMException('Shared workers require the native agent scheduler','NotSupportedError')}}})
  try {
    const {subscribeSseAdmin}=await import(pathToFileURL(source+'/src/lib/api/sse-shared-worker-client.ts').href+'?unsupported')
    const one=subscribeSseAdmin(()=>{}),two=subscribeSseAdmin(()=>{})
    expect(attempts).toBe(1);expect(starts).toBe(2)
    expect(warnings.length).toBe(1);expect(String(warnings[0][1])).toContain('native agent scheduler')
    one();expect(stops).toBe(0);two();expect(stops).toBe(1);two();expect(stops).toBe(1)
  }finally{console.warn=prior}
})
test('unexpected constructor errors remain visible and do not start fallback',async()=>{
  const failure=new Error('broken worker initialization')
  Object.assign(globalThis,{SharedWorker:class{constructor(){throw failure}}})
  const baseline=starts
  const {subscribeSseAdmin}=await import(pathToFileURL(source+'/src/lib/api/sse-shared-worker-client.ts').href+'?unexpected')
  expect(()=>subscribeSseAdmin(()=>{})).toThrow(failure)
  expect(starts).toBe(baseline)
})

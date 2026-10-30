import { test, expect } from 'bun:test'
import { pathToFileURL } from 'node:url'
const source=process.env.DERP_TEST_REFERENCE
if(!source)throw new Error('Dedicated reference required')
const {openDesktopTarget}=await import(pathToFileURL(source+'/src/desktop/aluminos-native-open.ts').href)
test('host directory metadata is passed to typed native launch without suffix guessing',async()=>{
  const prior=globalThis.fetch;const requests:unknown[]=[];const opened:unknown[]=[]
  globalThis.fetch=async(url,options)=>{requests.push([url,JSON.parse(String(options?.body))]);return Response.json({path:'folder.with.dot',isDirectory:true,mediaType:'folder',absolutePath:'/host/private'})}
  try {
    await openDesktopTarget({openResolved:async(target:unknown)=>{opened.push(target)}},'folder.with.dot',true)
    expect(requests).toEqual([['/api/desktop/resolve',{path:'folder.with.dot',absolute:false}]])
    expect(opened).toEqual([{path:'folder.with.dot',isDirectory:true,mediaType:'folder',reader:true}])
  }finally{globalThis.fetch=prior}
})
test('legacy Qt open stays unchanged and performs no frontend metadata request',async()=>{
  const prior=globalThis.fetch;const opened:unknown[]=[]
  globalThis.fetch=async()=>{throw new Error('Unexpected frontend request')}
  try {await openDesktopTarget({open:async(...args:unknown[])=>{opened.push(args)}},'note.txt',false);expect(opened).toEqual([['note.txt',false]])}
  finally{globalThis.fetch=prior}
})
test('invalid host metadata never reaches the native service',async()=>{
  const prior=globalThis.fetch;let calls=0
  globalThis.fetch=async()=>Response.json({path:'x',isDirectory:'yes',mediaType:'text'})
  try {await expect(openDesktopTarget({openResolved:async()=>{calls++}},'x')).rejects.toBeDefined();expect(calls).toBe(0)}
  finally{globalThis.fetch=prior}
})

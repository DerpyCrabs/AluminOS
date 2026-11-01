// Host replay of ACTUAL native job wire receipts through the copied schema and
// clipboard/close handlers. It starts no backend, browser or guest.
import {createHash} from 'node:crypto'
import {readFileSync} from 'node:fs'
import {resolve} from 'node:path'
import {isDeepStrictEqual} from 'node:util'
const [frontend,receiptPath]=process.argv.slice(2).map(value=>resolve(value))
const sha=(path:string)=>createHash('sha256').update(readFileSync(path)).digest('hex')
const pins=[['src/features/explorer/file-jobs.ts','ffbb3ee5c17a6557f62893b2ab008bfbde4b2b14d2075caab26e01957b6a652a'],['src/desktop/aluminos-native-paste.ts','7e63e67c7489d0df2053fb60d039f329c151cdceb86b2c6895179ff830624498'],['src/desktop/close-handlers.ts','c5fb335f82a3c601c4517e013998874f468b9cd28a9f6cb574048380400bcab3']]
for(const [file,expected]of pins)if(sha(`${frontend}/${file}`)!==expected)throw new Error(`copied contract source hash changed: ${file}`)
const schemaPath=`${frontend}/src/features/explorer/file-jobs.ts`
const schemaSource=readFileSync(schemaPath,'utf8')
const start=schemaSource.indexOf('const jobSchema = Schema.Struct('),end=schemaSource.indexOf('\nexport type FileJob',start)
if(start<0||end<start)throw new Error('copied schema extraction no longer exact')
const {Schema,Effect}=await import(`${frontend}/node_modules/effect/dist/index.js`)
const jobSchema=new Function('Schema',schemaSource.slice(start,end)+';return jobSchema')(Schema)
const {pasteDesktopFiles}=await import(`${frontend}/src/desktop/aluminos-native-paste.ts`)
const {flushDesktopClose}=await import(`${frontend}/src/desktop/close-handlers.ts`)
const receipt=JSON.parse(readFileSync(receiptPath,'utf8'))
function validate(input:any){
  Schema.decodeUnknownSync(Schema.Array(jobSchema))(input.list)
  for(const item of input.cases)Schema.decodeUnknownSync(jobSchema)(item.progress)
  const logical=input.files.reduce((sum:number,file:any)=>sum+Buffer.byteLength(file.text),0)
  if(input.cases[0].progress.bytes!==logical||input.cases[1].progress.bytes!==Buffer.byteLength(input.bodies['Moved/note.txt'])||input.cases[2].progress.bytes!==0)throw new Error('logical bytes counter differs from committed native content')
  if(input.cases[0].progress.completed!==1||input.cases[1].progress.completed!==1||input.cases[2].progress.completed!==0)throw new Error('false item completion')
}
validate(receipt)
let negatives=0
for(const mutate of [
  (r:any)=>r.cases[0].progress.bytes=0,
  (r:any)=>delete r.cases[0].progress.bytes,
  (r:any)=>r.cases[2].progress.bytes=8,
  (r:any)=>r.cases[0].progress.errors=[{path:'x'}],
  (r:any)=>r.cases[1].progress.completed=0,
]){
  const changed=structuredClone(receipt);mutate(changed);let rejected=false;try{validate(changed)}catch{rejected=true}if(!rejected)throw new Error('corrupted actual native receipt accepted');negatives++
}
const generation='18446744073709551615'
for(const [index,item]of receipt.cases.entries()){
  const priorWindow=globalThis.window,priorFetch=globalThis.fetch
  const completions:unknown[]=[];let entered!:()=>void,release!:(value:Response)=>void
  const arrived=new Promise<void>(resolve=>entered=resolve),response=new Promise<Response>(resolve=>release=resolve)
  const bridge=Object.freeze({paste:async()=>{throw new Error('unexpected legacy paste')},hasFileClipboard:async()=>true,readFileClipboard:async()=>({paths:item.submit.paths,generation,cut:item.submit.operation==='move'}),completeFileClipboard:async(...args:unknown[])=>{completions.push(args)}})
  ;(globalThis as any).window={derpDesktop:bridge}
  globalThis.fetch=async(url,options)=>{
    if(url==='/api/file-jobs'){
      if(options?.method!=='POST'||!isDeepStrictEqual(JSON.parse(String(options.body)),item.submit))throw new Error('actual clipboard request differs from native job input')
      return Response.json(item.started)
    }
    if(url!==`/api/file-jobs/${encodeURIComponent(item.started.id)}`)throw new Error('unexpected native job request')
    entered();return response
  }
  try{
    const pending=pasteDesktopFiles(bridge,item.submit.destination,()=>{})
    await Promise.race([arrived,pending.then(()=>{throw new Error('clipboard completed without status request')},error=>{throw error})])
    let closed=false
    const closing=Effect.runPromise(flushDesktopClose()).then(()=>{closed=true})
    const observations=Promise.all([pending,closing].map(promise=>promise.then(value=>({ok:true,value}),error=>({ok:false,error:String(error)}))))
    await Promise.resolve();if(closed||completions.length)throw new Error('clipboard/close completed before actual job body')
    release(Response.json(item.progress))
    const results=await observations
    const successful=index<2
    if(results.some(result=>result.ok!==successful))throw new Error('actual native progress and clipboard/close result differ')
    if(successful&&(results[0]as any).value!==item.submit.paths.length)throw new Error('wrong clipboard transfer count')
    if(JSON.stringify(completions)!==JSON.stringify([[generation,successful]]))throw new Error('wrong opaque clipboard generation completion')
  }finally{globalThis.fetch=priorFetch;(globalThis as any).window=priorWindow}
}
console.log(JSON.stringify({passed:true,cases:receipt.cases.length,corruption_negatives:negatives,logical_copy_bytes:receipt.cases[0].progress.bytes,logical_move_bytes:receipt.cases[1].progress.bytes,physical_payload_copy_bytes:receipt.physical_payload_copy_bytes,receipt_sha256:sha(receiptPath),job_schema_sha256:sha(schemaPath),clipboard_handler_sha256:sha(`${frontend}/src/desktop/aluminos-native-paste.ts`),close_handler_sha256:sha(`${frontend}/src/desktop/close-handlers.ts`),bun:process.versions.bun,guest:false}))

process.exit(0) // Copied query model timers are irrelevant after all handler receipts complete.

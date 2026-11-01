// Real copied frontend path-mutation acceptance; no guest/browser injection.
import {createHash} from 'node:crypto'
import {readFileSync} from 'node:fs'
import {resolve} from 'node:path'
const [frontend,receiptPath]=process.argv.slice(2).map(value=>resolve(value))
const source=`${frontend}/src/lib/files/path-mutation.ts`
const {parsePathMutation,applyWindowPathMutation}=await import(source)
const receipt=JSON.parse(readFileSync(receiptPath,'utf8'))
let viewer:any={type:'viewer',source:{kind:'local',rootPath:'Created'},iconPath:'Created/雪.txt',initialState:{viewing:'Created/雪.txt'}}
let moved=0,removed=0
for(const operation of receipt.transferCases) for(const event of operation.events){
  const mutation=parsePathMutation(event)
  if(!mutation) continue
  viewer=applyWindowPathMutation(viewer,mutation);if(mutation.type==='path-moved')moved++;else removed++
}
if(moved!==2||viewer.initialState.viewing!=='Renamed/renamed.txt'||viewer.source.rootPath!=='Renamed'||viewer.iconPath!=='Renamed/renamed.txt')throw new Error('real copied path handler did not retarget native events')
for(const mutation of [{type:'path-moved',oldPath:'Created'},{type:'path-moved',oldPath:1,newPath:'x'},{type:'files-changed',oldPath:'x',newPath:'y'}]) if(parsePathMutation(mutation)!==null)throw new Error('invalid mutation accepted')
const sibling={type:'viewer',source:{kind:'local'},initialState:{viewing:'Renamed2/file'}}
if(applyWindowPathMutation(sibling,{type:'path-moved',oldPath:'Renamed',newPath:'Moved'})!==sibling)throw new Error('prefix sibling mutated')
const sha=(p:string)=>createHash('sha256').update(readFileSync(p)).digest('hex')
console.log(JSON.stringify({passed:true,copied_path_handler_sha256:sha(source),native_receipt_sha256:sha(receiptPath),moves:moved,removals:removed,negatives:4,bun:process.versions.bun,guest:false}))

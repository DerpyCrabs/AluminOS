// Run on assigned ARM with pinned Bun and the authenticated copied frontend.
// Import the REAL normal frontend schema, without modifying its implementation.
import {createHash} from 'node:crypto'
import {readFileSync} from 'node:fs'
import {resolve} from 'node:path'
const [frontend,receiptPath]=process.argv.slice(2).map(value=>resolve(value))
if (!frontend||!receiptPath) throw new Error('copied frontend and native receipt required')
const {Schema}=await import(`${frontend}/node_modules/effect/dist/index.js`)
const {directoryFilesSchema}=await import(`${frontend}/src/lib/files/file-schemas.ts`)
const raw=readFileSync(receiptPath)
const receipt=JSON.parse(raw.toString())
const decoded=Schema.decodeUnknownSync(directoryFilesSchema)(receipt.wireListed)
if (decoded.files.length!==3) throw new Error('actual native fixture entries missing')
for(const omit of ['name','path','type','size','extension','isDirectory']) {
  const corrupted=structuredClone(receipt.wireListed)
  delete corrupted.files[0][omit]
  let rejected=false
  try {Schema.decodeUnknownSync(directoryFilesSchema)(corrupted)} catch {rejected=true}
  if(!rejected) throw new Error(`negative missing-${omit} did not reject`)
}
const sha=(path:string)=>createHash('sha256').update(readFileSync(path)).digest('hex')
console.log(JSON.stringify({passed:true,receipt_sha256:sha(receiptPath),schema_sha256:sha(`${frontend}/src/lib/files/file-schemas.ts`),frontend_lock_sha256:sha(`${frontend}/bun.lock`),bun:process.versions.bun,entries:decoded.files.length,missing_field_negatives:6,guestHosting:false}))

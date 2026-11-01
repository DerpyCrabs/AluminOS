// Authenticate served bytes and inspect the COMPILED reachable module graph.
// Static ABI qualification only: no browser, backend, guest or JS app startup.
import {readFileSync,readdirSync,lstatSync,writeFileSync} from 'node:fs'
import {resolve,relative,dirname,posix} from 'node:path'
import {createHash} from 'node:crypto'
const [dependencies,assetInput,manifestInput,kind,pasteInput,bridgeInput,kernelInput,imageInput,sourceManifestInput,outputInput]=process.argv.slice(2)
if(!outputInput||!['fixture','build'].includes(kind))throw new Error('closed fixture/build ABI arguments required')
const sha=(bytes:Uint8Array|string)=>createHash('sha256').update(bytes).digest('hex')
const hashFile=(path:string)=>sha(readFileSync(path))
const assets=resolve(assetInput),manifestPath=resolve(manifestInput),paste=resolve(pasteInput),bridge=resolve(bridgeInput),kernel=resolve(kernelInput)
const sourceManifest=JSON.parse(readFileSync(sourceManifestInput,'utf8')),image=JSON.parse(readFileSync(imageInput,'utf8')),manifest=JSON.parse(readFileSync(manifestPath,'utf8'))
if(hashFile(sourceManifestInput)!==image.source_manifest_sha256)throw new Error('kernel source manifest hash mismatch')
if(sourceManifest.files['personality/derp-desktop/Bindings.cpp']!==hashFile(bridge)||sourceManifest.files['apps/derp/frontend/native-paste.ts']!==hashFile(paste))throw new Error('declared bridge/paste source mismatch')
const originalMap=kind==='fixture'?manifest.frontend:manifest.assets
if(!originalMap||typeof originalMap!=='object'||Array.isArray(originalMap))throw new Error('missing closed asset map')
if(kind==='build'&&manifest.paste!==hashFile(paste))throw new Error('compiled source provenance differs')
const expected:Record<string,string>={}
for(const [input,digest]of Object.entries(originalMap)){
 const name=kind==='build'?input.replace(/^dist\/client\//,''):input
 if(!name||name.startsWith('/')||name.includes('\\')||posix.normalize(name)!==name||name.split('/').some(part=>!part||part==='.'||part==='..')||!/^[0-9a-f]{64}$/.test(String(digest))||name in expected)throw new Error('noncanonical asset manifest')
 expected[name]=String(digest)
}
const frontendAssetCount=Object.keys(expected).length
if(kind==='fixture'){if(!/^[0-9a-f]{64}$/.test(manifest.standalone_browser)||'assets/desktop-ux.html' in expected)throw new Error('missing/conflicting declared ordinary browser fixture');expected['assets/desktop-ux.html']=manifest.standalone_browser}
const actual:Record<string,string>={}
function inventory(directory:string){for(const entry of readdirSync(directory)){const path=resolve(directory,entry),stat=lstatSync(path);if(stat.isSymbolicLink())throw new Error('linked asset rejected');if(stat.isDirectory())inventory(path);else if(stat.isFile())actual[relative(assets,path).split('\\').join('/')]=hashFile(path);else throw new Error('nonregular asset rejected')}}
if(lstatSync(assets).isSymbolicLink())throw new Error('linked asset root rejected')
inventory(assets)
if(JSON.stringify(Object.keys(actual).sort())!==JSON.stringify(Object.keys(expected).sort()))throw new Error('asset set differs')
for(const name in expected)if(actual[name]!==expected[name])throw new Error(`asset hash differs: ${name}`)
const bytes=readFileSync(kernel)
if(sha(bytes)!==image.kernel_sha256||image.fat_files.kernel.sha256!==image.kernel_sha256||bytes.length!==image.fat_files.kernel.bytes)throw new Error('kernel bytes differ')
const bridgeText=readFileSync(bridge,'utf8'),names=['hasFileClipboard','readFileClipboard','completeFileClipboard']
const linked:Record<string,boolean>={},declared:Record<string,boolean>={}
const targets:Record<string,string>={hasFileClipboard:'has_files',readFileClipboard:'file_clipboard',completeFileClipboard:'complete_transfer'}
for(const name of names){linked[name]=bytes.includes(Buffer.from(name))||bytes.includes(Buffer.from(name,'utf16le'));declared[name]=new RegExp(`\\{"${name}"sv,${name==='completeFileClipboard'?2:0},${targets[name]}\\}`).test(bridgeText)}
const {parseAst}=await import(`${resolve(dependencies)}/node_modules/rolldown/dist/parse-ast-index.mjs`)
const html=readFileSync(resolve(assets,'index.html'),'utf8'),entry:string[]=[]
for(const match of html.matchAll(/<script\b([^>]*)>/gi)){const attrs=match[1];if(!/\btype\s*=\s*["']module["']/i.test(attrs))continue;const src=attrs.match(/\bsrc\s*=\s*["']([^"']+)["']/i);if(src)entry.push(src[1].replace(/^\//,''))}
if(entry.length!==1)throw new Error('exactly one compiled module entry required')
const visited=new Set<string>(),queue=[...entry],adapters:any[]=[],legacy:any[]=[],calls:Record<string,number>={}
function walk(node:any,visit:(node:any)=>void){if(!node||typeof node!=='object')return;if(typeof node.type==='string')visit(node);for(const [key,value]of Object.entries(node)){if(key==='parent')continue;if(Array.isArray(value))for(const child of value)walk(child,visit);else if(value&&typeof value==='object')walk(value,visit)}}
function literal(node:any){if(node?.type==='TemplateElement')return node.value?.cooked??null;if(node?.type==='TemplateLiteral')return node.expressions.length===0&&node.quasis.length===1?node.quasis[0].value.cooked:null;return typeof node?.value==='string'?node.value:typeof node?.raw==='string'&&node.type==='StringLiteral'?node.raw.slice(1,-1):null}
function member(node:any){if(node?.type!=='MemberExpression'||node.object?.type!=='Identifier')return null;const name=node.computed?literal(node.property):node.property?.name;return typeof name==='string'?{receiver:node.object.name,name}:null}
while(queue.length){
 const file=queue.shift()!;if(visited.has(file))continue;if(!(file in actual)||!/[.]m?js$/.test(file))throw new Error(`module not authenticated: ${file}`);visited.add(file)
 const source=readFileSync(resolve(assets,file),'utf8'),ast=parseAst(source,null,file)
 walk(ast,(node:any)=>{
  if(node.type==='ImportDeclaration'||node.type==='ExportNamedDeclaration'||node.type==='ExportAllDeclaration'||node.type==='ImportExpression'){
   const specifier=literal(node.source);if(specifier){const next=specifier.startsWith('/')?specifier.slice(1):specifier.startsWith('.')?posix.normalize(posix.join(posix.dirname(file),specifier)):null;if(!next||next.startsWith('../'))throw new Error('external/noncanonical compiled import');queue.push(next)}
  }
  if(node.type==='CallExpression'){const method=member(node.callee);if(method&&names.includes(method.name))calls[method.name]=(calls[method.name]??0)+1}
  if(!['FunctionDeclaration','FunctionExpression','ArrowFunctionExpression'].includes(node.type))return
  const receivers=new Map<string,Set<string>>();let submit=false,poll=false
  walk(node.body,(child:any)=>{
   if(child.type==='CallExpression'){const method=member(child.callee);if(method){if(!receivers.has(method.receiver))receivers.set(method.receiver,new Set());receivers.get(method.receiver)!.add(method.name)}}
   const value=literal(child);if(value==='/api/file-jobs')submit=true;if(value==='/api/file-jobs/')poll=true
  })
  for(const [receiver,methods]of receivers){
   const fragment=source.slice(node.start,node.end),record={file,start:node.start,end:node.end,sha256:sha(fragment),receiver,name:node.id?.name??null,source_fragment:fragment}
   if(methods.has('hasFileClipboard')&&methods.has('paste')&&!methods.has('readFileClipboard')&&!methods.has('completeFileClipboard'))legacy.push(record)
   if(!['hasFileClipboard','readFileClipboard','completeFileClipboard','paste'].every(name=>methods.has(name))||!submit||!poll)continue
   // Bind method calls to this function's actual bridge parameter, excluding
   // nested functions which shadow it. Unrelated aliases/decoys cannot merge.
   if(node.params?.[0]?.type!=='Identifier'||node.params[0].name!==receiver||!node.id?.name)continue
   const bound=new Set<string>();let boundSubmit=false,boundPoll=false
   function boundWalk(child:any){
    if(!child||typeof child!=='object')return
    if(child!==node.body&&['FunctionDeclaration','FunctionExpression','ArrowFunctionExpression'].includes(child.type)){
     let shadows=false;for(const param of child.params??[])walk(param,(binding:any)=>{if(binding.type==='Identifier'&&binding.name===receiver)shadows=true});if(shadows)return
    }
    if(child.type==='CallExpression'){const method=member(child.callee);if(method?.receiver===receiver)bound.add(method.name)}
    const value=literal(child);if(value==='/api/file-jobs')boundSubmit=true;if(value==='/api/file-jobs/')boundPoll=true
    for(const value of Object.values(child)){if(Array.isArray(value))for(const part of value)boundWalk(part);else if(value&&typeof value==='object')boundWalk(value)}
   }
   boundWalk(node.body)
   let uses=0;walk(ast,(child:any)=>{if(child.type==='CallExpression'&&child.callee?.type==='Identifier'&&child.callee.name===node.id.name)uses++})
   if(['hasFileClipboard','readFileClipboard','completeFileClipboard','paste'].every(name=>bound.has(name))&&boundSubmit&&boundPoll&&uses>0)adapters.push({...record,direct_calls:uses})
  }
 })
}
const compatible=adapters.length>0&&names.every(name=>linked[name]&&declared[name])
const result={checker_sha256:hashFile(resolve(process.argv[1])),compatible_static:compatible,runtime_clipboard_qualified:false,classification:compatible?'compiled-source-kernel-static-ABI-compatible':'compiled-adapter-missing-or-kernel-ABI-mismatch',assets_manifest_sha256:hashFile(manifestPath),asset_count:frontendAssetCount,served_asset_count:Object.keys(actual).length,legacy_native_paste_unavailable:/\{"paste"sv,1,unavailable\}/.test(bridgeText),asset_hashes:actual,entry,reachable_modules:[...visited].sort(),compiled_calls:calls,compiled_adapters:adapters,compiled_legacy_paste_functions:legacy,paste_source_sha256:hashFile(paste),bridge_source_sha256:hashFile(bridge),kernel_sha256:sha(bytes),kernel_methods_declared:declared,required_native_targets:targets,kernel_method_strings_linked:linked,parser_sha256:hashFile(`${resolve(dependencies)}/node_modules/rolldown/dist/parse-ast-index.mjs`),bun:process.versions.bun,guest:false}
writeFileSync(outputInput,JSON.stringify(result,null,2)+'\n')
console.log(JSON.stringify({compatible_static:compatible,asset_count:result.asset_count,reachable_modules:visited.size,compiled_calls:calls,adapters:adapters.length,kernel_methods_linked:linked,runtime_clipboard_qualified:false}))
process.exit(compatible?0:1)

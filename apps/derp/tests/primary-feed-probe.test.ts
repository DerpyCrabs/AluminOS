import {test,expect} from 'bun:test'
import {readFileSync} from 'node:fs'
import vm from 'node:vm'
const source=readFileSync(new URL('./fixtures/primary-feed-probe.js',import.meta.url),'utf8')
const metadata=JSON.stringify({files:[{name:'keep.txt',path:'CopyTarget/keep.txt',size:12,isDirectory:false,type:'text',extension:'txt'}]})
function context(native:boolean,ok=true,body=metadata){
 let appended:any,fetches=0
 const bridge=Object.freeze({})
 const globals={window:Object.freeze(native?{derpDesktop:bridge}:{}),document:{createElement(){return{style:{},disabled:false}},body:{appendChild(button:any){appended=button}}},async fetch(url:string){fetches++;expect(url).toContain('broker_primary_probe=1');return{ok,async text(){return body}}}}
 vm.runInNewContext(source,globals)
 return{button:()=>appended,fetches:()=>fetches}
}
test('probe never touches native app documents and fetch is admitted only by physical button action',async()=>{
 const native=context(true);expect(native.button()).toBeUndefined();expect(native.fetches()).toBe(0)
 const primary=context(false);expect(primary.fetches()).toBe(0);expect(primary.button().textContent).toBe('PRIMARY FETCH PROBE')
 await primary.button().onclick();expect(primary.fetches()).toBe(1);expect(primary.button().textContent).toBe('PRIMARY FETCH OK');expect(primary.button().style.background).toBe('#009966')
})
test('bad status and wrong payload cannot produce success pixels',async()=>{
 for(const input of [[false,metadata],[true,'wrong file'],[true,'keep.txt'],[true,JSON.stringify({error:'keep.txt'})],[true,metadata.replace('CopyTarget/keep.txt','Wrong/keep.txt')]] as const){const c=context(false,...input);await c.button().onclick();expect(c.button().textContent).toBe('PRIMARY FETCH FAILED');expect(c.button().style.background).toBe('#aa0033')}
})

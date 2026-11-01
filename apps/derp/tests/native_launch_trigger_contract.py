#!/usr/bin/env python3
"""Run the authenticated served-source listener and audit frozen bridge/trace.

This is host-only source/actual retained trace evidence, not a new guest pass.
"""
import argparse,hashlib,json,os,re,subprocess
from pathlib import Path
ROOT=Path(__file__).resolve().parents[3]
def sha(p):return hashlib.sha256(p.read_bytes()).hexdigest()
def main():
 p=argparse.ArgumentParser(description=__doc__);p.add_argument('output',type=Path);a=p.parse_args();out=a.output.absolute();assert os.uname().machine=='aarch64'and out.resolve()==out and not out.exists()and out.is_relative_to(ROOT/'artifacts');out.mkdir(parents=True)
 inv=ROOT/'target/xtask/logs/run-1793501465638593148-2217203';manifest=inv/'source-manifest.json';assert sha(manifest)=='d56bd87136d00d56657c5ea45306a9f92b20d72fedabc492ba5a514deb5531f7';source=inv/'source';fresh=ROOT/'artifacts/derp/clipboard-abi01/fresh';audit=fresh/'postbuild-source-audit.json';assert sha(audit)=='fea5891116a94915482d560521e5295f040537e8ad85e55fb6fe176631dba8fc'
 listener=fresh/'source/src/desktop/aluminos-native-shortcuts.ts';assert sha(listener)=='de606df25f80705988a6c660297a8005415c316025e3130a025d5033e702d326';bridge=source/'personality/derp-desktop/Bindings.cpp';assert sha(bridge)=='b0c88c1f1c9748c1946b01873c29e6137ba08cf73e8c4385857ab834c14ade84';seat=source/'kernel/src/browser_input.rs';assert sha(seat)=='144c50bda98976e398df64d5bcd8ebcf90d3472560f79bc5481fed069ddb87a2';native=source/'kernel/src/derp_native.rs';assert sha(native)=='bda58a6b953867a8ef4dc4c67bba62cbd14773429209e757acc9ad84b310f1d0'
 operations=listener.with_name('operations.ts');assert sha(operations)=='f52add84f4d762cbf554e5e40e7e46489dd14d40956b393f01b5eca5529d8fa3'
 bun=ROOT/'artifacts/bun/bun-linux-aarch64/bun';assert sha(bun)=='354c2b049c716aca07b2e5cddb887928ac58950675d1258bb6312083917793b6'
 test=r'''
const assert=require('node:assert/strict');const calls=[],registrations=[];
const target=new EventTarget();globalThis.window=target;
const add=target.addEventListener.bind(target);target.addEventListener=(name,fn,options)=>{registrations.push([name,options]);add(name,fn,options);};
const {registerDesktopShortcuts}=await import(LISTENER);
const bridge={openResolved(){},openRoot(){calls.push('root');},reopenClosed(){calls.push('reopen');},close(){calls.push('close');}};
const dispose=registerDesktopShortcuts(bridge,target);assert.deepEqual(registrations,[['keydown',true]]);
function key(name,shiftKey=false,type='keydown'){const e=Object.assign(new Event(type,{cancelable:true}),{key:name,shiftKey,ctrlKey:true,altKey:false,metaKey:false});target.dispatchEvent(e);return e;}
function finished(){return new Promise(resolve=>{const listener=e=>{if(!e.detail.pending){target.removeEventListener('desktop-operation',listener);resolve(e.detail);}};target.addEventListener('desktop-operation',listener);});}
let done=finished();assert.equal(key('n').defaultPrevented,true);assert.equal((await done).error,undefined);assert.deepEqual(calls,['root']);
done=finished();assert.equal(key('t',true).defaultPrevented,true);assert.equal((await done).error,undefined);assert.deepEqual(calls,['root','reopen']);
key('n',false,'keyup');key('t',true,'keyup');await Promise.resolve();assert.deepEqual(calls,['root','reopen']);
key('t');key('n',true);assert.deepEqual(calls,['root','reopen']);
dispose();assert.equal(key('n').defaultPrevented,false);assert.deepEqual(calls,['root','reopen']);
console.log(JSON.stringify({trigger:'keydown',calls,keyup_calls:0,operation_path:'actual Effect/effectweb'}));
'''
 cases=[]
 for name,expected in [('actual-keydown',0),('keyup-registration-mutant',1)]:
  executed=listener
  if expected:
   executed=out/'keyup-mutant.ts';text=listener.read_text();assert text.count("addEventListener('keydown'")==1;text=text.replace("addEventListener('keydown'","addEventListener('keyup'");text=text.replace("from './operations'",'from '+json.dumps(str(operations)));executed.write_text(text)
  path=out/(name+'.mjs');path.write_text(test.replace('LISTENER',json.dumps(str(executed))));run=subprocess.run([str(bun),str(path)],stdout=subprocess.PIPE,stderr=subprocess.STDOUT,text=True);(out/(name+'.log')).write_text(run.stdout);assert(run.returncode==0)==(expected==0);cases.append({'case':name,'exit':run.returncode,'executed_sha256':sha(path),'listener_sha256':sha(executed)})
 cpp=re.sub(r'\s+','',bridge.read_text())
 for needle in ['promise(vm,live(view)&&!host->open(view,""sv,false).is_error())','promise(vm,live(view)&&!host->reopen_closed(view).is_error())','{"openRoot"sv,0,root}','{"reopenClosed"sv,0,reopen_closed}']:assert needle in cpp,needle
 # Preserve actual successful historical trace without pretending its old
 # releases prove the new ownership controller or a successful CtrlN guest.
 raw=ROOT/'artifacts/derp/native-files-domain-host01/capsule/serial.log';serial=raw.read_text();start=serial.index('derp-native closed view=4');end=serial.index('derp-native ready view=5',start);slice=serial[start:end];assert "key: Us('t'), state: Pressed"in slice;assert slice.index("key: Us('t'), state: Pressed")<slice.index('derp-native launch view=5')<slice.index('NodeId(30))), active: true');(out/'historical-baseline-reopen.txt').write_text(slice)
 pins={str(path.relative_to(ROOT)):sha(path)for path in[manifest,audit,listener,operations,bridge,seat,native,raw]};result={'scope':'authenticated source listener actually executed; frozen bridge immediate call audit; retained historical reopen timing only; no CtrlN guest positive/no VM','inputs':pins,'cases':cases,'historical_slice_sha256':sha(out/'historical-baseline-reopen.txt'),'runtime_sha256':sha(bun),'runtime_version':subprocess.check_output([str(bun),'--version'],text=True).strip(),'runner_sha256':sha(Path(__file__))};(out/'result.json').write_text(json.dumps(result,indent=2)+'\n');print(json.dumps(result,indent=2))
if __name__=='__main__':main()

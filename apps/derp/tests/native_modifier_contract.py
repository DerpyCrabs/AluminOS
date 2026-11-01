#!/usr/bin/env python3
"""Compile the actual frozen seat conversion against authenticated LibWeb ABI.

ARM host test only. No kernel/image build, VM, frontend or source mutation.
"""
import argparse,hashlib,importlib.util,json,os,re,subprocess
from pathlib import Path
ROOT=Path(__file__).resolve().parents[3]
def sha(p):return hashlib.sha256(p.read_bytes()).hexdigest()
def main():
 parser=argparse.ArgumentParser(description=__doc__);parser.add_argument('output',type=Path);a=parser.parse_args();out=a.output.absolute()
 if os.uname().machine!='aarch64'or out.resolve()!=out or out.exists()or not out.is_relative_to(ROOT/'artifacts'):raise ValueError('assigned ARM +fresh owned output required')
 spec=importlib.util.spec_from_file_location('actual_modifier_gate',ROOT/'apps/derp/native_file_gate.py');gate=importlib.util.module_from_spec(spec);spec.loader.exec_module(gate);inv=ROOT/'target/xtask/logs/run-1793501465638593148-2217203';manifest=inv/'source-manifest.json';assert sha(manifest)=='d56bd87136d00d56657c5ea45306a9f92b20d72fedabc492ba5a514deb5531f7';source=inv/'source/kernel/src/browser_input.rs';assert sha(source)==gate.MODIFIER_SOURCE_SHA256==json.loads(manifest.read_text())['files']['kernel/src/browser_input.rs'];text=source.read_text();functions=re.findall(r'^pub fn browser_modifiers\(system:u32\)->u32 \{\n[^}]*\n\}',text,re.M);assert len(functions)==1;function=functions[0]
 sdk=ROOT/'artifacts/derp/native-files-image02/sdk-headers.json';assert sha(sdk)=='e5f7842af161cf89bbc406a23c8bd93367e7d376ec9edc44cef51e0f96812d28';headers=json.loads(sdk.read_text())['headers'];records=[value for key,value in headers.items()if key.endswith('/LibWeb/UIEvents/KeyCode.h')];assert len(records)==1;header=Path(records[0]['resolved']);assert header.resolve()==header and not header.is_symlink()and sha(header)==records[0]['sha256']==gate.MODIFIER_ABI_HEADER_SHA256;enum=re.search(r'enum KeyModifier \{[^}]*\}',header.read_text()).group();ctrl=re.search(r'Mod_Ctrl\s*=\s*\(1 << (\d+)\)',enum);assert ctrl;pointer_ctrl=1<<int(ctrl[1]);assert(gate.SYSTEM_CTRL,gate.BROWSER_POINTER_CTRL,gate.BROWSER_POINTER_UNMODIFIED)==(4,pointer_ctrl,0)
 compiler=Path(subprocess.check_output([str(Path.home()/'.cargo/bin/rustup'),'which','--toolchain','nightly-2026-10-26','rustc'],text=True).strip());version=subprocess.check_output([str(compiler),'-vV'],text=True);assert 'host: aarch64-unknown-linux-gnu'in version;out.mkdir(parents=True);(out/'frozen-browser-modifiers.rs').write_text(function+'\n');(out/'LibWeb-KeyModifier.txt').write_text(enum+'\n');cases=[]
 test='\n#[test] fn production_conversion_matches_pinned_browser_abi(){assert_eq!(browser_modifiers(4),'+str(pointer_ctrl)+');assert_ne!(browser_modifiers(4),4);assert_eq!(browser_modifiers(0),0);assert_eq!(browser_modifiers(1),4);assert_eq!(browser_modifiers(8),1);}\n'
 for name,code,case_test,expected in [('wrong-domain-mutant',function.replace('((system>>1)&2)','((system>>1)&4)'),test,False),('native-key-mask-as-browser-expectation',function,test.replace('assert_eq!(browser_modifiers(4),2)','assert_eq!(browser_modifiers(4),4)'),False),('actual-frozen-production',function,test,True)]:
  assert(name!='wrong-domain-mutant')or code!=function;path=out/(name+'.rs');path.write_text(code+case_test);binary=out/name;argv=[str(compiler),'--edition=2024','--test',str(path),'-o',str(binary)]
  with(out/(name+'-compile.log')).open('wb')as log:built=subprocess.run(argv,stdout=log,stderr=subprocess.STDOUT)
  assert built.returncode==0,'actual source compile failed'
  with(out/(name+'-run.log')).open('wb')as log:run=subprocess.run([str(binary),'--nocapture'],stdout=log,stderr=subprocess.STDOUT)
  assert(run.returncode==0)==expected,'production modifier regression outcome differs';cases.append({'case':name,'expected_pass':expected,'exit':run.returncode,'command':argv,'source_sha256':sha(path),'binary_sha256':sha(binary)})
 result={'scope':'actual frozen production function extraction/ARM execution +pinned SDK enum; no OS/image build or guest','guest_source_manifest_sha256':sha(manifest),'production_source_sha256':sha(source),'extracted_function_sha256':sha(out/'frozen-browser-modifiers.rs'),'sdk_headers_manifest_sha256':sha(sdk),'LibWeb_KeyCode_header_sha256':sha(header),'system_key_Ctrl':4,'browser_pointer_Ctrl':pointer_ctrl,'park_unmodified':0,'compiler':str(compiler),'compiler_sha256':sha(compiler),'compiler_version':version,'cases':cases,'gate_sha256':sha(ROOT/'apps/derp/native_file_gate.py'),'runner_sha256':sha(Path(__file__))};(out/'result.json').write_text(json.dumps(result,indent=2)+'\n');print(json.dumps(result,indent=2))
if __name__=='__main__':main()

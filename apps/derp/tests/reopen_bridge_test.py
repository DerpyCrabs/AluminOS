#!/usr/bin/env python3
"""Execute the actual Reopen C++ callback with guard/result stubs on ARM host.

Also syntax-check the complete bindings with the existing authenticated SDK
command. No kernel, frontend assets, image or VM is produced.
"""
import argparse,hashlib,importlib.util,json,os,subprocess
from pathlib import Path
ROOT=Path(__file__).resolve().parents[3]
def sha(p):return hashlib.sha256(p.read_bytes()).hexdigest()
def main():
 p=argparse.ArgumentParser(description=__doc__);p.add_argument('output',type=Path);a=p.parse_args();out=a.output.absolute()
 if os.uname().machine!='aarch64'or out.resolve()!=out or out.exists()or not out.is_relative_to(ROOT/'artifacts'):raise ValueError('fresh owned ARM source-test output required')
 image=json.loads((ROOT/'artifacts/derp/native-files-image02/image-auth.json').read_text());record=image['compiler_provenance']['derp'];provenance=Path(record['path']);assert sha(provenance)==record['sha256'];old=provenance.parent/'Bindings-command.json';command=json.loads(old.read_text())
 spec=importlib.util.spec_from_file_location('reopen_compile_inputs',ROOT/'personality/browser-shell/compile_inputs.py');inputs=importlib.util.module_from_spec(spec);spec.loader.exec_module(inputs);compiler,libraries=inputs.authenticate(command)
 out.mkdir(parents=True);env={'PATH':'/usr/bin:/bin','HOME':str(Path.home()),'LANG':'C.UTF-8','LD_LIBRARY_PATH':str(libraries)};source=ROOT/'personality/derp-desktop/Bindings.cpp';text=source.read_text();start=text.index('static JS::ThrowCompletionOr<JS::Value> reopen_closed(');end=text.index('static JS::ThrowCompletionOr<JS::Value> copy(',start);function=text[start:end];assert function.count('reopen_closed(')==2
 prefix=r'''
using u64=unsigned long long;using uint32_t=unsigned;
namespace JS{struct VM{};using Value=bool;template<class T>using ThrowCompletionOr=T;}
static bool valid,error;static unsigned live_calls,native_calls,count,trace_return;
struct Row{u64 view;unsigned stage,status;};static Row rows[3];
#define CHECK(value) do{if(!(value))__builtin_trap();}while(0)
extern "C" uint32_t aluminos_derp_v1_reopen_trace(u64 view,uint32_t stage,uint32_t status){CHECK(count<3);rows[count++]={view,stage,status};return trace_return;}
static bool live(u64 view){CHECK(view==29);++live_calls;return valid;}
struct Result{bool is_error()const{return error;}};
struct Native{Result reopen_closed(u64 view){CHECK(view==29);++native_calls;return {};}};
static Native instance;static Native const* host=&instance;
static bool promise(JS::VM&,bool accepted){return accepted;}
'''.replace('Result reopen_closed(u64 view){','Result reopen_closed(u64 view)const{')
 suffix=r'''
int main(){JS::VM vm;for(unsigned v=0;v<2;++v)for(unsigned e=0;e<2;++e)for(unsigned t=0;t<2;++t){valid=v;error=e;trace_return=t;live_calls=native_calls=count=0;bool accepted=reopen_closed(29,vm);CHECK(accepted==(valid&&!error));CHECK(live_calls==1);CHECK(native_calls==(valid?1:0));CHECK(count==3);CHECK(rows[0].view==29&&rows[0].stage==0&&rows[0].status==0);CHECK(rows[1].view==29&&rows[1].stage==1&&rows[1].status==(valid?0:1));CHECK(rows[2].view==29&&rows[2].stage==2&&rows[2].status==(accepted?0:1));}return 0;}
'''
 cases=[]
 for name,body,expected in [('actual',function,0),('missing-live-guard',function.replace('valid && !host','!host'),1),('wrong-result-receipt',function.replace('2,accepted?0:1','2,accepted?1:0'),1)]:
  if name!='actual':assert body!=function
  cpp=out/(name+'.cpp');cpp.write_text(prefix+body+suffix);binary=out/name;argv=[str(compiler),'--target=aarch64-linux-gnu','-std=c++20','-nostdinc++','-nostdlib++',str(cpp),'-o',str(binary)]
  with(out/(name+'-compile.log')).open('wb')as log:compile_result=subprocess.run(argv,cwd=ROOT,env=env,stdout=log,stderr=subprocess.STDOUT)
  assert compile_result.returncode==0,'source fixture compile failed';run=subprocess.run([str(binary)],cwd=out,env=env,stdout=subprocess.PIPE,stderr=subprocess.STDOUT);(out/(name+'-run.log')).write_bytes(run.stdout);assert(run.returncode==0)==(expected==0);cases.append({'case':name,'exit':run.returncode,'argv':argv,'source_sha256':sha(cpp),'binary_sha256':sha(binary)})
 # Transform only source/output/dependency flags; never write the frozen cache.
 syntax=command[:];index=syntax.index('-c');syntax[index+1]=str(source);syntax.remove('-c')
 for flag in ['-o','-MF','-MT','-MQ','-MJ','--serialize-diagnostics']:
  while flag in syntax:index=syntax.index(flag);del syntax[index:index+2]
 syntax=[arg for arg in syntax if arg not in ['-MD','-MMD','-MP']];syntax.append('-fsyntax-only');(out/'syntax-command.json').write_text(json.dumps(syntax,indent=2)+'\n')
 with(out/'syntax.log').open('wb')as log:syntax_result=subprocess.run(syntax,cwd=ROOT/'artifacts/cxx/work/build/aarch64-browser',env=env,stdout=log,stderr=subprocess.STDOUT)
 assert syntax_result.returncode==0,'full bindings SDK syntax check failed'
 result={'scope':'actual callback host ARM behavior8cases +2rejecting mutants and fullSDK syntax only; no kernel/image/VM','source_sha256':sha(source),'compiler':str(compiler),'compiler_sha256':sha(compiler),'compiler_version':subprocess.check_output([str(compiler),'--version'],env=env,text=True),'frozen_compile_command_sha256':sha(old),'cases':cases,'full_sdk_syntax_exit':syntax_result.returncode,'syntax_command_sha256':sha(out/'syntax-command.json'),'checker_sha256':sha(Path(__file__))};(out/'result.json').write_text(json.dumps(result,indent=2)+'\n');print(json.dumps(result,indent=2))
if __name__=='__main__':main()

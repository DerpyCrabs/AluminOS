#!/usr/bin/env python3
import hashlib,json,os,socket,subprocess
from pathlib import Path
assert socket.gethostname().split('.')[0]=='spark-13c3'
root=Path('/home/crab/Projects/AluminOS-cxx-arm');here=Path(__file__).resolve().parent.parent;out=root/'reactivation-13-tests';out.mkdir()
w=root/'browser-base';compiler=w/'host/usr/lib/llvm-19/bin/clang++';os.environ['LD_LIBRARY_PATH']=str(w/'host/usr/lib/aarch64-linux-gnu')
commands=[];results=[]
for version,overlay in [('baseline12',root/'derivative12/source/include'),('corrected13',here/'source/include')]:
 binary=out/version
 command=[str(compiler),'-std=c++23','-O2','-pthread','-I'+str(overlay),'-I'+str(w/'native-source/mlibc/subprojects/frigg/include'),str(here/'tests/reactivation.cpp'),'-o',str(binary)]
 commands.append(command);r=subprocess.run(command,stdout=subprocess.PIPE,stderr=subprocess.STDOUT,text=True);(out/(version+'-compile.log')).write_text(r.stdout);assert r.returncode==0,r.stdout
 for mode in ('owner','remote','mixed3-4','mixed4-3','16384'):
  r=subprocess.run([str(binary),mode],stdout=subprocess.PIPE,stderr=subprocess.STDOUT,text=True);(out/(version+'-'+mode+'.log')).write_text(r.stdout)
  expected=0 if version=='corrected13' or mode=='16384' else 1
  results.append(dict(version=version,mode=mode,expected_status=expected,actual_status=r.returncode,output=r.stdout));assert r.returncode==expected,results[-1]
(out/'commands.json').write_text(json.dumps(commands,indent=2)+'\n');(out/'results.json').write_text(json.dumps(results,indent=2)+'\n');print(json.dumps(results,indent=2))

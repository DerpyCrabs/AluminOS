#!/usr/bin/env python3
"""ARM-host executable contract and an actual Busy-dropping negative mutation."""
import argparse,shutil,subprocess,time
from pathlib import Path
p=argparse.ArgumentParser();p.add_argument('output',type=Path,nargs='?');a=p.parse_args();out=(a.output or Path(__file__).resolve().parents[2]/'target/audio-period-tests'/str(time.time_ns())).resolve()
if not any(part in ('target','artifacts') for part in out.parts):raise ValueError('ignored output required')
out.mkdir(parents=True,exist_ok=False);source=Path(__file__).resolve().parent
for name in ('good','drop-busy'):
    root=out/name;root.mkdir();shutil.copyfile(source/'period-test.cpp',root/'test.cpp')
    header=(source/'period.h').read_text()
    if name=='drop-busy':header=header.replace('if(result==0)retained=false;','if(result==0 || result==1)retained=false;')
    (root/'period.h').write_text(header)
    with (root/'compile.log').open('wb') as log:
        subprocess.run(['clang++','-std=c++23','-O2','-Wall','-Wextra','-Werror',str(root/'test.cpp'),'-o',str(root/'test')],stdout=log,stderr=log,check=True,timeout=60)
    with (root/'run.log').open('wb') as log:
        result=subprocess.run([str(root/'test')],stdout=log,stderr=log,timeout=5)
    (root/'status.txt').write_text(str(result.returncode)+'\n')
    assert (result.returncode==0)==(name=='good'),name
print('PASS: production period retention passes; dropping Busy consumes the callback and is rejected')

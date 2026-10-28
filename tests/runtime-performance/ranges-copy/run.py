#!/usr/bin/env python3
"""Run only on Spark1, one compiler process and CPU5 benchmark process."""
import csv,hashlib,json,pathlib,shlex,statistics,subprocess,collections
root=pathlib.Path(__file__).resolve().parent
repo=root.parents[2]
remote_dir='/home/crab/Projects/AluminOS-ranges-copy01'
compiler='/home/crab/Projects/AluminOS-cxx-arm/browser-base/host/usr/lib/llvm-19/bin/clang'
def remote(cmd,**kwargs):
 return subprocess.run(['ssh','spark-1',cmd],check=True,**kwargs)
def capture(name,cmd):
 with (root/name).open('wb') as out: remote(cmd,stdout=out)
def summarize():
 cells=collections.defaultdict(list)
 for row in csv.DictReader((root/'raw.csv').open()):
  if int(row['trial'])>=0:cells[tuple(row[k] for k in ('implementation','api','scenario','bytes','source_offset','destination_offset','iterations'))].append(int(row['ns']))
 summary=[]
 for key,values in cells.items():
  assert len(values)==21,(key,len(values))
  summary.append(dict(zip(('implementation','api','scenario','bytes','source_offset','destination_offset','iterations'),key),samples=21,median_ns=statistics.median(values),p95_ns=sorted(values)[19]))
 (root/'summary.json').write_text(json.dumps(summary,indent=2)+'\n')
if __name__=='__main__':
 remote('mkdir '+remote_dir) # New run only; never overwrite prior evidence.
 for path in [root/'matrix.c',repo/'arch/aarch64/memory-routines/candidate.s',repo/'arch/aarch64/memory-routines/ranges-copy-candidate.s']:
  remote('cat > '+remote_dir+'/'+path.name,input=path.read_bytes())
 env='export LD_LIBRARY_PATH=/home/crab/Projects/AluminOS-cxx-arm/browser-base/host/usr/lib/aarch64-linux-gnu; '
 command=f'{env}cd {remote_dir} && {compiler} -std=c17 -O3 -fno-builtin -Wall -Wextra -Werror matrix.c candidate.s ranges-copy-candidate.s -ldl -o matrix'
 remote('test '+subprocess.check_output(['ssh','spark-1','sha256sum '+compiler],text=True).split()[0]+' = 4060e277c6c20c389669d58a15505ba6e663c358020a0a32700a63b9169173c1')
 remote(command)
 capture('environment-before.txt',f'date -u; uname -a; lscpu; ps -eo pid,comm,psr,pcpu --sort=-pcpu | head -12; sha256sum {compiler} /lib/aarch64-linux-gnu/libc.so.6')
 measure=f'cd {remote_dir} && taskset -c 5 ./matrix > raw.csv 2> check.txt'
 (root/'command.json').write_text(json.dumps({'build':command,'run':measure,'source_sha256':hashlib.sha256((root/'matrix.c').read_bytes()).hexdigest()},indent=2)+'\n')
 remote(measure)
 for name in ['raw.csv','check.txt']:capture(name,f'cat {remote_dir}/{name}')
 capture('disassembly.txt',f'objdump -d {remote_dir}/matrix')
 capture('environment-after.txt',f'date -u; sha256sum {remote_dir}/matrix {remote_dir}/matrix.c; ldd --version; readelf -n /lib/aarch64-linux-gnu/libc.so.6; ps -eo pid,comm,psr,pcpu --sort=-pcpu | head -12')
 summarize()

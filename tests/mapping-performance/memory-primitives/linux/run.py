#!/usr/bin/env python3
"""Compile/check on Spark VM by default; explicitly request --measure for timing."""
import argparse,hashlib,json,pathlib,shlex,subprocess,statistics
root=pathlib.Path(__file__).resolve().parent
wrapper='/home/crab/Projects/AluminOS-linux-comparison/recipe/ssh.sh'
remote_dir='/home/aluminos/memory-primitives-reference'
p=argparse.ArgumentParser();p.add_argument('--measure',action='store_true');p.add_argument('--fill',action='store_true');args=p.parse_args()
name='fill' if args.fill else 'copy'
prefix='fill-' if args.fill else ''
source=name+'.c'
def remote(command,**kwargs):
    return subprocess.run(['ssh','spark-3',shlex.join([wrapper,command])],check=True,**kwargs)
def capture(name,command):
    with (root/(prefix+name)).open('wb') as out: remote(command,stdout=out)
remote('mkdir -p '+remote_dir)
remote('cat > '+remote_dir+'/'+source,input=(root/source).read_bytes())
compiler='/home/aluminos/linux-comparison/tools/host/usr/lib/llvm-19/bin/clang'
env='export LD_LIBRARY_PATH=/home/aluminos/linux-comparison/tools/host/usr/lib/aarch64-linux-gnu; '
compile_cmd=f'{env}cd {remote_dir} && {compiler} -std=c17 -O3 -fno-builtin -Wall -Wextra -Werror {source} -ldl -o {name}'
remote(compile_cmd)
capture('disassembly.txt',f'objdump -d {remote_dir}/{name}')
capture('build-environment.txt',f'{env}uname -a; {compiler} --version; sha256sum {remote_dir}/{source} {remote_dir}/{name}; ldd {remote_dir}/{name}')
remote(f'cd {remote_dir} && ./{name} --check-only > {prefix}check.stdout 2> {prefix}check.txt')
capture('check.txt',f'cat {remote_dir}/{prefix}check.txt')
command=f'cd {remote_dir} && ./{name} > {prefix}raw.csv 2> {prefix}metadata.txt'
(root/(prefix+'command.json')).write_text(json.dumps({'compile':compile_cmd,'measure':command,'source_sha256':hashlib.sha256((root/source).read_bytes()).hexdigest(),'orchestration':'python3 tests/mapping-performance/memory-primitives/linux/run.py'+(' --fill' if args.fill else '')+' --measure'},indent=2)+'\n')
if args.measure:
    capture('environment-before.txt','date -u; uname -a; cat /proc/cpuinfo; cat /proc/meminfo; cat /proc/pressure/memory; ps -eo comm,rss --sort=-rss | head -12')
    remote(command)
    capture('raw.csv',f'cat {remote_dir}/{prefix}raw.csv')
    capture('metadata.txt',f'cat {remote_dir}/{prefix}metadata.txt')
    capture('libc-provenance.txt',"ldd --version; sha256sum /lib/aarch64-linux-gnu/libc.so.6; readelf -n /lib/aarch64-linux-gnu/libc.so.6")
    capture('environment-after.txt','date -u; cat /proc/meminfo; cat /proc/pressure/memory; ps -eo comm,rss --sort=-rss | head -12')
    import csv,collections
    cells=collections.defaultdict(list)
    fields=('implementation','bytes','destination_offset','value','iterations') if args.fill else ('implementation','bytes','source_offset','destination_offset','iterations')
    for r in csv.DictReader((root/(prefix+'raw.csv')).open()):
        if int(r['trial'])>=0:
            cells[tuple(r[k] for k in fields)].append(int(r['ns']))
    summary=[]
    for key,values in cells.items():
        assert len(values)==21
        summary.append(dict(zip(fields,key),samples=21,median_ns=statistics.median(values),p95_ns=sorted(values)[19]))
    (root/(prefix+'summary.json')).write_text(json.dumps(summary,indent=2)+'\n')

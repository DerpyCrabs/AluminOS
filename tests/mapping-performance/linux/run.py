#!/usr/bin/env python3
"""Local orchestration; compilation, execution and summary generation run in guest."""
import pathlib,shlex,subprocess,json
root=pathlib.Path(__file__).resolve().parent
wrapper='/home/crab/Projects/AluminOS-linux-comparison/recipe/ssh.sh'
def remote(command,**kw):return subprocess.run(['ssh','spark-3',shlex.join([wrapper,command])],check=True,**kw)
source=(root/'mapping.c').read_bytes()
remote('mkdir -p /home/aluminos/mapping-performance')
remote('cat > /home/aluminos/mapping-performance/mapping.c',input=source)
cmd='cd /home/aluminos/mapping-performance && export LD_LIBRARY_PATH=/home/aluminos/linux-comparison/tools/host/usr/lib/aarch64-linux-gnu && /home/aluminos/linux-comparison/tools/host/usr/lib/llvm-19/bin/clang -std=c17 -O3 -Wall -Wextra -Werror mapping.c -o mapping && ./mapping separated > raw.csv 2> metadata.txt'
(root/'command.json').write_text(json.dumps({'command':cmd,'orchestration':'python3 tests/mapping-performance/linux/run.py'},indent=2)+'\n')
remote(cmd)
for name,command in [('metadata.txt','cat /home/aluminos/mapping-performance/metadata.txt'),('raw.csv','cat /home/aluminos/mapping-performance/raw.csv'),('environment.txt','uname -a; getconf PAGESIZE; cat /sys/kernel/mm/transparent_hugepage/enabled; cat /sys/kernel/mm/transparent_hugepage/defrag; cat /proc/cpuinfo; cat /proc/meminfo; env LD_LIBRARY_PATH=/home/aluminos/linux-comparison/tools/host/usr/lib/aarch64-linux-gnu /home/aluminos/linux-comparison/tools/host/usr/lib/llvm-19/bin/clang --version; sha256sum /home/aluminos/mapping-performance/mapping.c /home/aluminos/mapping-performance/mapping; ps -eo comm,rss --sort=-rss | head -12')]:
 with (root/name).open('wb') as out:remote(command,stdout=out)

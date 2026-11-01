"""Actual099 gather/scan bodies and AK containers on controlled allocation ports.

No synthetic pointer seeds, register clearing, stack clearing or scan filtering.
Usage: test_roots.py SOURCE PREPARATION_MANIFEST FRESH_OUTPUT [--original]
The original source must fail inactive-cell checks; true roots must still pass.
"""
import argparse,hashlib,importlib.util,json,pathlib,subprocess
P=pathlib.Path;HERE=P(__file__).resolve().parent
p=argparse.ArgumentParser(description=__doc__)
for n in ('source','manifest','output'):p.add_argument(n,type=P)
p.add_argument('--original',action='store_true');a=p.parse_args();S=a.source.resolve();O=a.output.absolute()
if O.exists()or O.resolve()!=O or O.is_relative_to(S)or not any(n in O.parts for n in ('target','artifacts')):raise ValueError('fresh ignored output required')
O.mkdir();used={};pins=json.loads(a.manifest.read_text())['files']
def src(n):
    q=S/n;h=hashlib.sha256(q.read_bytes()).hexdigest();v=pins['work/native-source/ladybird/'+n]
    if h!=(v if isinstance(v,str)else v['sha256']):raise ValueError('authenticated099 source required: '+n)
    used[n]=h;return q.read_text()
def block(s,key):
    b=s.index(key);i=s.index('{',b)+1;d=1
    while d:d+=(s[i]=='{')-(s[i]=='}');i+=1
    return s[b:i]
h=src('Libraries/LibGC/Heap.cpp');hh=src('Libraries/LibGC/Heap.h');b=src('Libraries/LibGC/HeapBlock.h')
for n in ('Libraries/LibGC/Internals.h','Libraries/LibGC/HeapRoot.h','AK/StackInfo.cpp'):src(n)
if not a.original:
    spec=importlib.util.spec_from_file_location('collector_enumeration',HERE/'prepare.py');m=importlib.util.module_from_spec(spec);spec.loader.exec_module(m);h=m.transform(h)
methods=block(b,'    template<typename Callback>\n    void for_each_cell(')+'\n'+block(b,'    template<Cell::State state, typename Callback>')+'\n'+block(b,'    Cell* cell_from_possible_pointer(')
head=(HERE/'fixtures/ports.h.in').read_text().replace('BLOCK_METHODS',methods).replace('BLOCK_ITERATOR',block(hh,'    template<typename Callback>\n    void for_each_block('))
(O/'include/LibGC').mkdir(parents=True);(O/'include/LibGC/Export.h').write_text('#pragma once\n#define GC_API\n');(O/'ports.h').write_text(head)
parts=block(h,'static void add_possible_value(')+'\n'+block(h,'void Heap::find_min_and_max_block_addresses(')+'\n'+block(h,'template<typename Callback>\nstatic void for_each_cell_among_possible_pointers(')+'\n'+block(h,'void Heap::gather_roots(')+'\n'+block(h,'NO_SANITIZE_ADDRESS void Heap::gather_conservative_roots(')
(O/'actual.cpp').write_text('#include "ports.h"\nnamespace GC{'+parts+'}\n');(O/'main.cpp').write_bytes((HERE/'fixtures/main.cpp').read_bytes())
# Separate TUs prevent devirtualizing the controlled must-survive query or
# hoisting the post-collection assertions' cell lookup into the actual scan.
cmd=['clang++','-std=c++23','-O2','-g','-fno-omit-frame-pointer','-Wno-unqualified-std-cast-call','-Wno-user-defined-literals','-I'+str(O/'include'),'-I'+str(S),'-I'+str(S/'Libraries'),str(O/'actual.cpp'),str(O/'main.cpp'),str(S/'AK/StackInfo.cpp'),'-pthread','-o',str(O/'actual')]
(O/'command.json').write_text(json.dumps(cmd));(O/'pins.json').write_text(json.dumps(used,indent=2))
with(O/'compile.log').open('wb')as f:r=subprocess.run(cmd,stdout=f,stderr=subprocess.STDOUT,timeout=60)
if r.returncode:raise SystemExit(r.returncode)
results={}
for mode in ('inactive','no-enumeration','caller','must-survive','multiple','mixed','caller-last'):
    r=subprocess.run([str(O/'actual'),mode],capture_output=True,timeout=10);(O/(mode+'.log')).write_bytes(r.stdout+r.stderr);results[mode]=r.returncode;print(mode,r.returncode,r.stdout.decode().strip(),flush=True)
(O/'result.json').write_text(json.dumps({'original':a.original,'results':results},indent=2));raise SystemExit(any(results.values()))

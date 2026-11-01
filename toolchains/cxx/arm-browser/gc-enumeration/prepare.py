"""Inventory blocks and scan caller roots before enumerating must-survive cells."""
import argparse,hashlib,importlib.util,json,os,shlex,subprocess
from pathlib import Path
HERE=Path(__file__).resolve().parent
PIN='74308365e9b5334b950360ca4f29c1ed314d970d5759391df6cf50934f3cf472'
OLD='''    for_each_block([&](auto& block) {
        all_live_heap_blocks.set(&block);

        if (block.overrides_must_survive_garbage_collection()) {
            block.template for_each_cell_in_state<Cell::State::Live>([&](Cell* cell) {
                if (cell->must_survive_garbage_collection()) {
                    roots.set(cell, HeapRoot { .type = HeapRoot::Type::MustSurviveGC });
                }
            });
        }

        return IterationDecision::Continue;
    });

    m_gather_embedder_roots(roots);
    gather_conservative_roots(roots, all_live_heap_blocks);'''
NEW='''    // Inventory blocks without examining cells: collector-local Cell pointers
    // must not become roots in the subsequent register and stack scan.
    for_each_block([&](auto& block) {
        all_live_heap_blocks.set(&block);
        return IterationDecision::Continue;
    });

    m_gather_embedder_roots(roots);
    gather_conservative_roots(roots, all_live_heap_blocks);

    for_each_block([&](auto& block) {
        if (block.overrides_must_survive_garbage_collection()) {
            block.template for_each_cell_in_state<Cell::State::Live>([&](Cell* cell) {
                if (cell->must_survive_garbage_collection()) {
                    roots.set(cell, HeapRoot { .type = HeapRoot::Type::MustSurviveGC });
                }
            });
        }

        return IterationDecision::Continue;
    });'''
def sha(p):return hashlib.sha256(Path(p).read_bytes()).hexdigest()
def transform(text):
    if hashlib.sha256(text.encode()).hexdigest()!=PIN or text.count(OLD)!=1:raise ValueError('exact native099 Heap preimage required')
    return text.replace(OLD,NEW)
def main():
    p=argparse.ArgumentParser(description=__doc__)
    for n in ('source','sdk','database','output'):p.add_argument(n,type=Path)
    a=p.parse_args();sdk=a.sdk.resolve();out=a.output.absolute()
    if os.uname().machine!='aarch64' or out.exists() or out.resolve()!=out or out.is_relative_to(sdk):raise ValueError('fresh external ARM shadow required')
    spec=importlib.util.spec_from_file_location('native099_tools',HERE.parent/'idle-retirement/prepare.py');base=importlib.util.module_from_spec(spec);spec.loader.exec_module(base)
    if sha(a.database)!=base.DATABASE or sha(sdk/'host/usr/lib/llvm-19/bin/clang++')!=base.COMPILER:raise ValueError('pinned native099 toolchain required')
    relative='Libraries/LibGC/Heap.cpp';text=transform((a.source/relative).read_text());rows=[r for r in json.loads(a.database.read_text())if r['file']==base.OLD+'/native-source/ladybird/'+relative]
    if len(rows)!=1:raise ValueError('unique original Heap TU required')
    args=[s.replace(base.OLD,str(sdk))for s in shlex.split(rows[0]['command'])]
    if args.count('-c')!=1 or args.count('-o')!=1 or [s for s in args if s.startswith('--target=')]!=['--target=aarch64-unknown-aluminos']:raise ValueError('ARM command changed')
    args[args.index('-c')+1]=str(out/'source'/relative);args[args.index('-o')+1]=str(out/'Heap.cpp.o');args+=['-MD','-MF',str(out/'Heap.cpp.d')]
    path=out/'source'/relative;path.parent.mkdir(parents=True);path.write_text(text)
    env={'PATH':'/usr/bin:/bin','LANG':'C.UTF-8','LD_LIBRARY_PATH':str(sdk/'host/usr/lib/aarch64-linux-gnu')};(out/'command.json').write_text(json.dumps({'argv':args,'environment':env,'cwd':str(sdk/'build/aarch64-browser')},indent=2))
    with(out/'compile.log').open('wb')as log:r=subprocess.run(args,cwd=sdk/'build/aarch64-browser',env=env,stdout=log,stderr=subprocess.STDOUT)
    result={'exit':r.returncode,'source_sha256':sha(path),'object_sha256':sha(out/'Heap.cpp.o')if r.returncode==0 else None};(out/'result.json').write_text(json.dumps(result,indent=2));print(json.dumps(result));raise SystemExit(r.returncode)
if __name__=='__main__':main()

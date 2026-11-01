"""Join already-started child teardown before destroying its active ancestor."""
import argparse,hashlib,importlib.util,json,os,shlex,subprocess
from pathlib import Path
HERE=Path(__file__).resolve().parent
IDLE=HERE.parent/'idle-retirement/prepare.py'
IDLE_PIN='a1de4d09a8c5dea8ab6a76444deeccb98ed1fde5ab1e53d9b23f0575a4512fa5'
PARENT_DOCUMENT='fb4fa756359338992d800c656fddcd1b7159d7e895b3f5ae2c4e64f97bb1a7c8'
OPEN='void Document::destroy_a_document_and_its_descendants(GC::Ptr<GC::Function<void()>> after_all_destruction)\n{'
JOIN='''
    // Iframe removal may already be tearing down a child that is no longer
    // in this document's DOM subtree. Join it before deactivating its ancestor:
    // otherwise its queued descendants cease to be runnable. The existing
    // child-destruction callback removes the flagged navigable when complete.
    for (auto const& navigable : HTML::all_navigables()) {
        auto container = navigable->container();
        if (!container || &container->document() != this || !navigable->has_been_destroyed())
            continue;
        HTML::queue_global_task(HTML::Task::Source::NavigationAndTraversal, relevant_global_object(*this), GC::create_function(heap(), [document = this, after_all_destruction] {
            document->destroy_a_document_and_its_descendants(after_all_destruction);
        }));
        return;
    }
'''
def sha(p):return hashlib.sha256(Path(p).read_bytes()).hexdigest()
def inherited():
 if sha(IDLE)!=IDLE_PIN:raise ValueError('pinned idle/style recipe required')
 spec=importlib.util.spec_from_file_location('joined_idle_parent',IDLE);m=importlib.util.module_from_spec(spec);spec.loader.exec_module(m);return m
def patch_document(text):
 if hashlib.sha256(text.encode()).hexdigest()!=PARENT_DOCUMENT or text.count(OPEN)!=1:raise ValueError('exact idle/style Document preimage required')
 return text.replace(OPEN,OPEN+JOIN)
def transform(original):
 result=inherited().transform(original);result['DOM/Document.cpp']=patch_document(result['DOM/Document.cpp']);return result
def main():
 p=argparse.ArgumentParser(description=__doc__);p.add_argument('source',type=Path);p.add_argument('sdk',type=Path);p.add_argument('database',type=Path);p.add_argument('output',type=Path);a=p.parse_args();src=a.source.resolve();sdk=a.sdk.resolve();out=a.output.absolute();parent=inherited()
 if os.uname().machine!='aarch64'or out.resolve()!=out or out.exists()or out.is_relative_to(sdk):raise ValueError('fresh external ARM shadow required')
 if sha(a.database)!=parent.DATABASE or sha(sdk/'host/usr/lib/llvm-19/bin/clang++')!=parent.COMPILER:raise ValueError('pinned native099 compiler/database required')
 original={n:(src/'Libraries/LibWeb'/n).read_text()for n in parent.PINS};changed=transform(original);rows=[r for r in json.loads(a.database.read_text())if r['file']==parent.OLD+'/native-source/ladybird/Libraries/LibWeb/DOM/Document.cpp']
 if len(rows)!=1:raise ValueError('unique original Document command required')
 row=rows[0];args=[v.replace(parent.OLD,str(sdk))for v in shlex.split(row['command'])]
 if args.count('-c')!=1 or args.count('-o')!=1 or [v for v in args if v.startswith('--target=')]!=['--target=aarch64-unknown-aluminos']:raise ValueError('ARM TU contract differs')
 args[args.index('-c')+1]=str(out/'source/Libraries/LibWeb/DOM/Document.cpp');args[args.index('-o')+1]=str(out/'Document.cpp.o');args.insert(1,'-I'+str(out/'source/Libraries'));args+=['-MD','-MF',str(out/'Document.cpp.d')];out.mkdir(parents=True)
 for name,text in changed.items():
  path=out/'source/Libraries/LibWeb'/name;path.parent.mkdir(parents=True,exist_ok=True);path.write_text(text)
 (out/'recipe.py').write_bytes(Path(__file__).read_bytes());env={'PATH':'/usr/bin:/bin','LANG':'C.UTF-8','LD_LIBRARY_PATH':str(sdk/'host/usr/lib/aarch64-linux-gnu')};(out/'command.json').write_text(json.dumps({'original':row,'argv':args,'cwd':str(sdk/'build/aarch64-browser'),'environment':env},indent=2)+'\n')
 with(out/'compile.log').open('wb')as log:r=subprocess.run(args,cwd=sdk/'build/aarch64-browser',env=env,stdout=log,stderr=subprocess.STDOUT)
 (out/'result.json').write_text(json.dumps({'exit':r.returncode,'sources':{n:hashlib.sha256(t.encode()).hexdigest()for n,t in changed.items()},'object_sha256':sha(out/'Document.cpp.o')if r.returncode==0 else None,'sdk_mutated':False,'inherited_idle_style_preserved':True},indent=2)+'\n');print((out/'result.json').read_text());raise SystemExit(r.returncode)
if __name__=='__main__':main()

"""Owned native099 idle-callback cleanup shadow; never mutates the SDK."""
import argparse,hashlib,importlib.util,json,os,shlex,subprocess
from pathlib import Path
HERE=Path(__file__).resolve().parent
PINS={'HTML/Window.cpp':'95bb9ccc8e21907122ac581bed396cdf56482287720ff2c00655e9fa1178b438','HTML/Window.h':'79efa84836aa68ab42eae31027f6276089398b0950c84127ede6e55e7dea19c4','DOM/Document.cpp':'9521d108ae0819ee5ab0e3661d32c44dc33760a80306fef47a8038bdfa0aad4f'}
STYLE=HERE.parents[1]/'shadow-invalidation/prepare.py'
STYLE_PIN='c6066f96924c0a17c8c456b501eab068c95c56ec5a4cf68e7d0a606c89047225'
DATABASE='8c379556e3fe4ddc9bb50d994d832a377e8eeaec0a9bad6320f4b85a62c038a9'
COMPILER='4060e277c6c20c389669d58a15505ba6e663c358020a0a32700a63b9169173c1'
OLD='/home/crab/Projects/AluminOS-closure15-normal01/work'
def sha(path):return hashlib.sha256(Path(path).read_bytes()).hexdigest()
def replace(text,old,new):
 if text.count(old)!=1:raise ValueError('unique idle cleanup preimage required')
 return text.replace(old,new)
def style_module():
 if sha(STYLE)!=STYLE_PIN:raise ValueError('pinned inherited style recipe required')
 spec=importlib.util.spec_from_file_location('idle_inherited_style',STYLE);module=importlib.util.module_from_spec(spec);spec.loader.exec_module(module);return module
def transform(original):
 if set(original)!=set(PINS)or any(hashlib.sha256(original[n].encode()).hexdigest()!=pin for n,pin in PINS.items()):raise ValueError('exact native099 idle source set required')
 result=dict(original);style=style_module();result['DOM/Document.cpp']=style.transform(original['DOM/Document.cpp'])
 result['HTML/Window.h']=replace(result['HTML/Window.h'],'    void cancel_idle_callback(u32 handle);','    void cancel_idle_callback(u32 handle);\n    void clear_idle_callbacks();')
 result['HTML/Window.cpp']=replace(result['HTML/Window.cpp'],'    auto handle = m_idle_callback_identifier;','''    auto handle = m_idle_callback_identifier;

    // A permanently destroyed document cannot enter another idle period.
    // A callback already running during destruction may try to enqueue again.
    if (associated_document().has_been_destroyed())
        return handle;''')
 result['HTML/Window.cpp']=replace(result['HTML/Window.cpp'],'// https://w3c.github.io/requestidlecallback/#dom-window-cancelidlecallback','''void Window::clear_idle_callbacks()
{
    m_idle_request_callbacks.clear();
    m_runnable_idle_callbacks.clear();
}

// https://w3c.github.io/requestidlecallback/#dom-window-cancelidlecallback''')
 result['DOM/Document.cpp']=replace(result['DOM/Document.cpp'],'''        // 2. Clear window's map of active timers.
        window.clear_map_of_active_timers();''','''        // 2. Clear window's map of active timers.
        window.clear_map_of_active_timers();

        // Native idle handlers own explicit callback roots. A destroyed Window
        // will not be visited by idle periods again; release both idle lists.
        if (auto* window_object = as_if<HTML::Window>(HTML::relevant_global_object(*this)))
            window_object->clear_idle_callbacks();''')
 if style.function(result['DOM/Document.cpp'])!=style.function(style.transform(original['DOM/Document.cpp'])):raise ValueError('inherited Document style function changed')
 return result

def main():
 p=argparse.ArgumentParser(description=__doc__);p.add_argument('source',type=Path);p.add_argument('sdk',type=Path);p.add_argument('database',type=Path);p.add_argument('output',type=Path);p.add_argument('--prepare-only',action='store_true');a=p.parse_args();src=a.source.resolve();sdk=a.sdk.resolve();out=a.output.absolute()
 if os.uname().machine!='aarch64'or out.resolve()!=out or out.exists()or out.is_relative_to(sdk):raise ValueError('fresh owned ARM shadow required')
 if sha(a.database)!=DATABASE:raise ValueError('pinned native099 compile database required')
 compiler=sdk/'host/usr/lib/llvm-19/bin/clang++'
 if sha(compiler)!=COMPILER:raise ValueError('pinned compiler required')
 original={n:(src/'Libraries/LibWeb'/n).read_text()for n in PINS};changed=transform(original);rows=json.loads(a.database.read_text());commands=[]
 for name in ['HTML/Window.cpp','DOM/Document.cpp']:
  relative='Libraries/LibWeb/'+name;matching=[r for r in rows if r['file']==OLD+'/native-source/ladybird/'+relative]
  if len(matching)!=1:raise ValueError('unique pinned TU command required')
  row=matching[0];args=shlex.split(row['command']);args=[v.replace(OLD,str(sdk))for v in args];args[0]=str(compiler)
  if args.count('-c')!=1 or args.count('-o')!=1 or [v for v in args if v.startswith('--target=')]!=['--target=aarch64-unknown-aluminos']:raise ValueError('pinned ARM TU shape required')
  args[args.index('-c')+1]=str(out/'source'/relative);obj=out/(Path(name).name+'.o');args[args.index('-o')+1]=str(obj);args.insert(1,'-I'+str(out/'source/Libraries'));args+=['-MD','-MF',str(out/(Path(name).name+'.d'))];commands.append((name,row,args))
 out.mkdir(parents=True)
 for name,text in changed.items():
  path=out/'source/Libraries/LibWeb'/name;path.parent.mkdir(parents=True,exist_ok=True);path.write_text(text)
 (out/'recipe.py').write_bytes(Path(__file__).read_bytes())
 for name,row,args in commands:
  stem=Path(name).name;(out/(stem+'-command.json')).write_text(json.dumps({'original':row,'argv':args,'cwd':str(sdk/'build/aarch64-browser')},indent=2)+'\n')
  if not a.prepare_only:
   with(out/(stem+'-compile.log')).open('wb')as log:r=subprocess.run(args,cwd=sdk/'build/aarch64-browser',env={'PATH':'/usr/bin:/bin','LANG':'C.UTF-8','LD_LIBRARY_PATH':str(sdk/'host/usr/lib/aarch64-linux-gnu')},stdout=log,stderr=subprocess.STDOUT)
   if r.returncode:raise SystemExit(r.returncode)
 print(json.dumps({'source':{n:hashlib.sha256(t.encode()).hexdigest()for n,t in changed.items()},'compiled':not a.prepare_only,'objects':{Path(n).name:sha(out/(Path(n).name+'.o'))for n,_,_ in commands}if not a.prepare_only else{}},indent=2))
if __name__=='__main__':main()

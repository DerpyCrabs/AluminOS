"""Actual099 parser/abort methods on typed DOM ports and production native dispatch.
Usage: test_abort.py SOURCE PREPARATION_MANIFEST FRESH_OUTPUT [--original]
SOURCE supplies authenticated HTMLParser.cpp, Document.cpp and native EventLoop.cpp.
"""
import argparse, hashlib, importlib.util, json, os, pathlib, subprocess
P=pathlib.Path; HERE=P(__file__).resolve().parent; ROOT=HERE.parents[3]
p=argparse.ArgumentParser(description=__doc__)
for n in ('source','manifest','output'):p.add_argument(n,type=P)
p.add_argument('--target-dir',type=P,required=True);p.add_argument('--original',action='store_true');a=p.parse_args();O=a.output.absolute()
if O.exists() or O.resolve()!=O or not any(n in O.parts for n in ('target','artifacts')):raise ValueError('fresh ignored output required')
O.mkdir(parents=True);pins=json.loads(a.manifest.read_text())['files'];used={}
def src(n):
    path=a.source/n;h=hashlib.sha256(path.read_bytes()).hexdigest();v=pins['work/native-source/ladybird/'+n]
    if h!=(v if isinstance(v,str) else v['sha256']):raise ValueError('authenticated099 source required: '+n)
    used[n]=h;return path.read_text()
def block(s,signature):
    start=s.index(signature);i=s.index('{',start)+1;depth=1
    while depth:depth+=(s[i]=='{')-(s[i]=='}');i+=1
    return s[start:i]
parser=src('Libraries/LibWeb/HTML/Parser/HTMLParser.cpp');document=src('Libraries/LibWeb/DOM/Document.cpp');native=src('Libraries/AluminOSBrowser/EventLoop.cpp')
spec=importlib.util.spec_from_file_location('abort_recipe',HERE/'prepare.py');recipe=importlib.util.module_from_spec(spec);spec.loader.exec_module(recipe)
if not a.original:parser=recipe.patch(parser)
start=parser.index('                    // 4. Block the tokenizer',parser.index('auto the_script = document().take_pending_parsing_blocking_script'))
end=parser.index('\n                }',start)
blocking='void HTMLParser::blocking(Script* the_script) {\n'+parser[start:end]+'\n}'
parts='namespace AluminOSBrowser{'+block(native,'void EventLoop::spin_until')+'}\nnamespace Web::HTML{'+block(parser,'void HTMLParser::abort()')+'\n'+blocking+'\n'+block(parser,'void HTMLParser::the_end(')+'}\nnamespace Web::DOM{'+block(document,'void Document::abort()')+'}\n'
main=r'''
int main(int argc,char**argv){
 parser_fixture_init();using namespace Web;std::string mode=argv[1];DOM::Document d;HTML::HTMLParser parser{&d};d.parser=&parser;DOM::Script script;
 bool end=mode.rfind("end-",0)==0;bool cancel=mode.find("abort")!=std::string::npos||mode.find("destroy")!=std::string::npos;
 bool destroy=mode.find("destroy")!=std::string::npos;bool no_parser=mode.find("null")!=std::string::npos;
 if(no_parser)d.parser=nullptr;
 if(mode=="end-ready-abort-later"){
  enqueue([&]{d.abort();});
  HTML::HTMLParser::the_end(&d,&parser);
  bool drained=false;enqueue([&]{drained=true;});while(!drained)aluminos_browser_v1_dispatch_one();
  assert(parser.aborted()&&d.m_active_parser_was_aborted);
  assert(!d.events&&!d.finished&&!d.detach);
  return 0;
 }
 if(mode=="fragment"){parser.m_parsing_fragment=true;d.deferred.push_back(&script);HTML::HTMLParser::the_end(&d,&parser);assert(!d.post&&!script.executed);return 0;}
 if(mode.find("deferred")!=std::string::npos)d.deferred.push_back(&script);
 if(mode.find("asap")!=std::string::npos)d.asap.push_back(&script);
 if(mode.find("load")!=std::string::npos)d.delay=true;
 if(mode.find("stylesheet")!=std::string::npos){d.blocked=true;script.ready=true;}
 if(mode.find("both")!=std::string::npos)d.blocked=true;
 unsigned callbacks=0;
 enqueue([&]{++callbacks;assert(parser.m_tokenizer.blocked||end);if(cancel){d.abort();if(destroy)d.destroyed=true;assert(no_parser||parser.aborted());fprintf(stderr,"native abort returned: parser=%d destroyed=%d script_ready=%d stylesheet_blocked=%d\n",parser.aborted(),d.destroyed,script.ready,d.blocked);}else{script.ready=true;d.blocked=false;d.asap.clear();d.delay=false;}});
 if(end)HTML::HTMLParser::the_end(&d,no_parser?nullptr:&parser);else parser.blocking(&script);
 assert(callbacks==1);
 if(cancel){assert(!script.executed);assert(!parser.m_tokenizer.unblocks);assert(!parser.m_tokenizer.updates);if(!no_parser)assert(parser.aborted()&&parser.m_tokenizer.aborted&&d.m_active_parser_was_aborted);if(end)assert(!d.post&&!d.finished);}
 else if(!end){assert(script.executed==1&&parser.m_tokenizer.unblocks==1&&parser.m_tokenizer.updates==1);}
 else {assert(d.post);if(mode.find("deferred")!=std::string::npos)assert(script.executed==1);}
 // Native FIFO sentinel drains pre-existing completion tasks, proving queued
 // DOM/load callbacks cannot deliver after cancellation. This is observation,
 // not a fabricated readiness transition or cancellation escape.
 auto before=d.events;bool drained=false;enqueue([&]{drained=true;});while(!drained)aluminos_browser_v1_dispatch_one();
 if(cancel)assert(d.events==before);
 if(!cancel&&end)assert(d.finished==1&&d.events==3);
 printf("%s PASS callbacks=%u executed=%u unblock=%u events=%u\n",mode.c_str(),callbacks,script.executed,parser.m_tokenizer.unblocks,d.events);
}
'''
(O/'actual.cpp').write_text((HERE/'fixtures/ports.cpp').read_text()+parts+main)
runtime=O/'runtime';runtime.mkdir();(runtime/'lib.rs').write_bytes((HERE/'fixtures/native.rs').read_bytes())
(runtime/'Cargo.toml').write_text('[package]\nname="parser-abort-runtime-fixture"\nversion="0.0.0"\nedition="2024"\n[lib]\npath="lib.rs"\ncrate-type=["staticlib"]\n[dependencies]\naluminos-browser-runtime={path='+json.dumps(str(ROOT/'personality/browser-runtime'))+'}\n[workspace]\n')
target=a.target_dir.resolve();cmd=['cargo','build','--manifest-path',str(runtime/'Cargo.toml'),'--target-dir',str(target),'-j','2'];env=dict(os.environ);env['CARGO_BUILD_JOBS']='2'
with(O/'runtime-build.log').open('wb')as log:subprocess.run(cmd,env=env,stdout=log,stderr=subprocess.STDOUT,check=True,timeout=120)
cmd=['c++','-std=c++23','-O0','-g',str(O/'actual.cpp'),str(target/'debug/libparser_abort_runtime_fixture.a'),'-ldl','-lpthread','-lm','-o',str(O/'actual')]
with(O/'compile.log').open('wb')as log:subprocess.run(cmd,stdout=log,stderr=subprocess.STDOUT,check=True,timeout=60)
cases=['blocking-abort','blocking-stylesheet-abort','blocking-both-abort','blocking-live','blocking-stylesheet-live','blocking-both-live','end-deferred-abort','end-asap-abort','end-load-abort','end-deferred-destroy-null','end-asap-destroy-null','end-load-destroy-null','end-deferred-live','end-asap-live','end-load-live','end-load-live-null','end-ready-abort-later','fragment']
results=[]
for case in cases:
    try:
        r=subprocess.run([str(O/'actual'),case],capture_output=True,timeout=5);code=r.returncode;out=r.stdout+r.stderr
    except subprocess.TimeoutExpired as e:code=124;out=(e.stdout or b'')+(e.stderr or b'')
    (O/(case+'.log')).write_bytes(out);results.append({'case':case,'exit':code});print(case,code,flush=True)
(O/'result.json').write_text(json.dumps({'original':a.original,'source':used,'results':results,'runtime_sources':{str(f.relative_to(ROOT)):hashlib.sha256(f.read_bytes()).hexdigest() for base in ('personality/browser-runtime/src','services/executor/src') for f in (ROOT/base).rglob('*.rs')}},indent=2))
raise SystemExit(any(r['exit']!=0 for r in results))

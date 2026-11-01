"""Actual099 lifecycle fragments + real Root registration on controlled ports.

No conservative stack roots are seeded. The fixture traces authenticated callback,
realm, Window and Page edge statements; it is not a full engine/GC or live-site test.
Usage: python3 -B test_lifetime.py SOURCE PREPARATION_MANIFEST FRESH_OUTPUT [--original]
"""
import pathlib,re,json,hashlib,subprocess,sys,importlib.util,argparse
parser=argparse.ArgumentParser(description=__doc__);parser.add_argument('source',type=pathlib.Path);parser.add_argument('manifest',type=pathlib.Path);parser.add_argument('output',type=pathlib.Path);parser.add_argument('--original',action='store_true');a=parser.parse_args();S=a.source.resolve();O=a.output.absolute()
if O.resolve()!=O or O.exists()or O.is_relative_to(S)or not any(n in O.parts for n in ['target','artifacts']):raise ValueError('fresh external ignored test output required')
O.mkdir(parents=True,exist_ok=False)
pins=json.loads(a.manifest.read_text())['files'];used={}
def source(n):
 p=S/n;raw=p.read_text();h=hashlib.sha256(p.read_bytes()).hexdigest();v=pins['work/native-source/ladybird/'+n];assert h==(v if isinstance(v,str)else v['sha256']);used[n]=h;return raw
def block(text,start):
 at=text.index(start);opening=text.index('{',at);depth=1;i=opening+1
 while depth:
  depth+=(text[i]=='{')-(text[i]=='}');i+=1
 return text[at:i]
w=source('Libraries/LibWeb/HTML/Window.cpp');d=source('Libraries/LibWeb/DOM/Document.cpp');window_header=source('Libraries/LibWeb/HTML/Window.h');
if not a.original:
 spec=importlib.util.spec_from_file_location('idle_fix',pathlib.Path(__file__).with_name('prepare.py'));recipe=importlib.util.module_from_spec(spec);spec.loader.exec_module(recipe);fixed=recipe.transform({'HTML/Window.cpp':w,'HTML/Window.h':window_header,'DOM/Document.cpp':d});w=fixed['HTML/Window.cpp'];d=fixed['DOM/Document.cpp']
rootcpp=source('Libraries/LibGC/Root.cpp');source('Libraries/LibGC/Root.h');cb=source('Libraries/LibWeb/WebIDL/CallbackType.cpp');realm=source('Libraries/LibJS/Runtime/Realm.cpp')
# Assert each production graph edge and emit its actual statement, not a
# supposed root for raw GC::Ref. Only RootImpl's real registry seeds marking.
def edge(text,function,field):
 part=block(text,function);line='visitor.visit('+field+');';assert line in part;return line
edges={'callback':block(cb,'void CallbackType::visit_edges'),'realm':block(realm,'void Realm::visit_edges'),'window':edge(w,'void Window::visit_edges','m_associated_document'),'document':edge(d,'void Document::visit_edges','m_page')}
(O/'include/LibGC').mkdir(parents=True,exist_ok=True)
(O/'include/LibGC/Export.h').write_text('#pragma once\n#define GC_API\n')
(O/'include/LibGC/Cell.h').write_text('''#pragma once
#include <LibGC/Ptr.h>
#include <vector>
namespace GC {class Heap;class Cell{public:struct Visitor{std::vector<Cell*> edges;void visit(Cell*p){if(p)edges.push_back(p);}template<class T>void visit(Ref<T>v){visit(static_cast<Cell*>(v.ptr()));}template<class T>void visit(Ptr<T>v){visit(static_cast<Cell*>(v.ptr()));}};Cell(Heap&h):h(h){};virtual~Cell()=default;Heap&heap(){return h;}virtual void visit_edges(Visitor&){};private:Heap&h;};}
''')
(O/'include/LibGC/Heap.h').write_text('''#pragma once
#include <LibGC/Cell.h>
#include <AK/Badge.h>
#include <unordered_set>
namespace GC{class RootImpl;class Heap{public:std::unordered_set<RootImpl*>roots;void did_create_root(AK::Badge<RootImpl>,RootImpl&r){roots.insert(&r);}void did_destroy_root(AK::Badge<RootImpl>,RootImpl&r){roots.erase(&r);}};}
''')
head='''#include <LibGC/Root.h>
#include <LibGC/Heap.h>
#include <AK/Function.h>
#include <cstdio>
#include <cstdlib>
#include <memory>
#include <vector>
#include <unordered_set>
#include <string>
extern "C" void ak_verification_failed(char const*s){fprintf(stderr,"VERIFY %s\\n",s);abort();}
extern "C" void ak_assertion_failed(char const*s){ak_verification_failed(s);}
char const*operator""_string(char const*s,size_t){return s;}
namespace JS {using Cell=GC::Cell;struct Completion{bool is_error()const{return false;}};struct Object:GC::Cell{using Cell::Cell;};struct HostDefined{void visit_edges(GC::Cell::Visitor&){};};struct Realm:GC::Cell{using Base=GC::Cell;using Visitor=GC::Cell::Visitor;using Cell::Cell;Cell*m_intrinsics{},*m_global_object{},*m_global_environment{};HostDefined*m_host_defined{};void visit_edges(Visitor&)override;};}
namespace Web {namespace HTML{struct Window;}namespace DOM{struct Document;}namespace RequestIdleCallback{struct IdleRequestOptions{};struct IdleDeadline:GC::Cell{using Cell::Cell;};}namespace WebIDL{struct CallbackType:GC::Cell{using Base=GC::Cell;CallbackType(GC::Heap&h,JS::Object&c,JS::Realm&r):Cell(h),callback(c),callback_context(r){}GC::Ref<JS::Object>callback;GC::Ref<JS::Realm>callback_context;unsigned calls{};AK::Function<void()>body;void visit_edges(Cell::Visitor&)override;};JS::Completion invoke_callback(CallbackType&c,decltype(nullptr),std::initializer_list<GC::Ref<RequestIdleCallback::IdleDeadline>>){++c.calls;if(c.body)c.body();return{};}}
namespace HTML {
'''
idle=block(w,'class IdleCallback :')+';\n'
rest='''struct IdleList{std::vector<NonnullRefPtr<IdleCallback>>v;void append(NonnullRefPtr<IdleCallback>x){v.push_back(std::move(x));}void clear(){v.clear();}bool is_empty()const{return v.empty();}void extend(IdleList const&o){for(auto const&x:o.v)v.push_back(x);}template<class F>void remove_first_matching(F f){for(auto i=v.begin();i!=v.end();++i)if(f(*i)){v.erase(i);break;}}NonnullRefPtr<IdleCallback>take_first(){auto x=v.front();v.erase(v.begin());return x;}};
struct WindowMixin{enum class AffectedAnyWebSockets{No,Yes};unsigned timers{},sources{};AffectedAnyWebSockets make_disappear_all_web_sockets(){return AffectedAnyWebSockets::No;}void forcibly_close_all_event_sources(){++sources;}void clear_map_of_active_timers(){++timers;}};using WindowOrWorkerGlobalScopeMixin=WindowMixin;
struct Window:JS::Object,WindowMixin{using Object::Object;DOM::Document*m_associated_document{};IdleList m_idle_request_callbacks,m_runnable_idle_callbacks;u32 m_idle_callback_identifier{};u32 request_idle_callback(WebIDL::CallbackType&,RequestIdleCallback::IdleRequestOptions const&);void cancel_idle_callback(u32);DOM::Document&associated_document(){return *m_associated_document;}void clear_idle_callbacks();void visit_edges(Cell::Visitor&)override;};
struct MessagePort{template<class F>static void for_each_message_port(F){};void disentangle(){}};
struct Task{DOM::Document const*d{};DOM::Document const*document()const{return d;}};struct Queue{template<class F>void remove_tasks_matching(F){}};struct Loop{Queue q;Queue&task_queue(){return q;}};Loop&main_thread_event_loop(){static Loop l;return l;}
struct Navigable{struct State{void set_document(decltype(nullptr)){}};struct Entry{State s;State*document_state(){return &s;}};Entry e;Entry*active_session_history_entry(){return &e;}};struct NavigableContainer{static std::vector<NavigableContainer*>all_instances(){return{};}DOM::Document&document(){abort();}Navigable*content_navigable(){return nullptr;}};struct Navigables{void remove(Navigable&){}};Navigables&all_navigables(){static Navigables n;return n;}
}
namespace DOM{struct Page:GC::Cell{using Cell::Cell;void navigable_document_destroyed(decltype(nullptr),HTML::Navigable&){}};struct Document:GC::Cell{using Cell::Cell;HTML::Window*window{};Page*m_page{};bool m_salvageable=true,m_has_been_destroyed=false;void*m_browsing_context{};void abort(){};bool has_been_destroyed()const{return m_has_been_destroyed;}HTML::Navigable*navigable(){return nullptr;}Page&page(){return *m_page;}void make_unsalvageable(char const*){m_salvageable=false;}void run_unloading_cleanup_steps();void destroy();void visit_edges(Cell::Visitor&)override;};}
namespace HTML {Window&relevant_global_object(DOM::Document&d){return *d.window;}Window&relevant_global_object(MessagePort&){abort();}}
namespace FileAPI{void run_unloading_cleanup_steps(DOM::Document&) {}}
template<class T>bool is(HTML::Window&){return true;}template<class T>T&as(HTML::Window&w){return static_cast<T&>(w);}template<class T>T*as_if(HTML::Window&w){return static_cast<T*>(&w);}
}
'''
prod='namespace JS{'+edges['realm']+'}\nnamespace Web::WebIDL{'+edges['callback']+'}\nnamespace Web::HTML{void Window::visit_edges(Cell::Visitor&visitor){'+edges['window']+'}\n'+block(w,'u32 Window::request_idle_callback')+'\n'+block(w,'void Window::cancel_idle_callback')+('\n'+block(w,'void Window::clear_idle_callbacks')if not a.original else'')+'}\nnamespace Web::DOM{void Document::visit_edges(Cell::Visitor&visitor){'+edges['document']+'}\n'+block(d,'void Document::run_unloading_cleanup_steps')+'\n'+block(d,'void Document::destroy')+'}\n'
main='''std::unordered_set<GC::Cell*>mark(GC::Heap&h){std::vector<GC::Cell*>q;for(auto*r:h.roots)q.push_back(r->cell());std::unordered_set<GC::Cell*>seen;while(!q.empty()){auto*c=q.back();q.pop_back();if(!seen.insert(c).second)continue;GC::Cell::Visitor v;c->visit_edges(v);for(auto*e:v.edges)q.push_back(e);}return seen;}
int main(int argc,char**argv){using namespace Web;GC::Heap heap;DOM::Page page(heap);DOM::Document doc(heap);HTML::Window window(heap);JS::Realm realm(heap);JS::Object function(heap);WebIDL::CallbackType callback(heap,function,realm);RequestIdleCallback::IdleDeadline deadline(heap);window.m_associated_document=&doc;doc.window=&window;doc.m_page=&page;realm.m_global_object=&window;std::string mode=argc>1?argv[1]:"pending";
 auto id=window.request_idle_callback(callback,{});if(heap.roots.size()!=1)return 10;
 if(mode=="cancel"||mode=="cancel-runnable"){if(mode=="cancel-runnable"){window.m_runnable_idle_callbacks.extend(window.m_idle_request_callbacks);window.m_idle_request_callbacks.clear();}window.cancel_idle_callback(id);if(!heap.roots.empty())return 11;doc.destroy();}
 else if(mode=="salvageable"){doc.run_unloading_cleanup_steps();if(heap.roots.size()!=1||window.m_idle_request_callbacks.v.size()!=1||window.timers!=0||callback.calls!=0)return 12;window.cancel_idle_callback(id);}
 else if(mode=="live"){auto owner=GC::make_root(window);if(!mark(heap).contains(&page))return 13;{auto live=window.m_idle_request_callbacks.take_first();live->invoke(deadline);if(callback.calls!=1)return 14;}if(heap.roots.size()!=1)return 15;}
 else if(mode=="other"){DOM::Page p2(heap);DOM::Document d2(heap);HTML::Window w2(heap);JS::Realm r2(heap);JS::Object f2(heap);WebIDL::CallbackType c2(heap,f2,r2);w2.m_associated_document=&d2;d2.window=&w2;d2.m_page=&p2;r2.m_global_object=&w2;{auto owner=GC::make_root(w2);w2.request_idle_callback(c2,{});doc.destroy();auto reachable=mark(heap);if(reachable.contains(&window)||!reachable.contains(&p2)||!reachable.contains(&c2))return 16;{auto live=w2.m_idle_request_callbacks.take_first();live->invoke(deadline);}if(c2.calls!=1||callback.calls!=0||heap.roots.size()!=1)return 17;}}
 else if(mode=="running"||mode=="running-requeue"){callback.body=[&]{doc.destroy();if(heap.roots.size()!=1||!mark(heap).contains(&page))abort();if(mode=="running-requeue"){auto next=window.request_idle_callback(callback,{});if(next<=id)abort();}};{auto running=window.m_idle_request_callbacks.take_first();running->invoke(deadline);if(callback.calls!=1)return 18;}if(!window.m_idle_request_callbacks.is_empty())return 19;}
 else{if(mode=="runnable"){window.m_runnable_idle_callbacks.extend(window.m_idle_request_callbacks);window.m_idle_request_callbacks.clear();}doc.destroy();if(mode=="duplicate")doc.destroy();}
 if(mode!="live"&&mode!="running"&&mode!="running-requeue"&&callback.calls!=0)return 20;auto marked=mark(heap);printf("case=%s registered=%zu callback=%d realm=%d window=%d document=%d page=%d destroyed=%d pending=%zu runnable=%zu calls=%u\\n",mode.c_str(),heap.roots.size(),marked.contains(&callback),marked.contains(&realm),marked.contains(&window),marked.contains(&doc),marked.contains(&page),doc.has_been_destroyed(),window.m_idle_request_callbacks.v.size(),window.m_runnable_idle_callbacks.v.size(),callback.calls);return heap.roots.empty()&&marked.empty()?0:1;}
'''
(O/'actual.cpp').write_text(head+idle+rest+prod+main);(O/'used-source-pins.json').write_text(json.dumps(used,indent=2)+'\n');print('generated',O)

command=['clang++','-std=c++23','-O0','-g','-Wno-unqualified-std-cast-call','-Wno-user-defined-literals','-I'+str(O/'include'),'-I'+str(S),'-I'+str(S/'Libraries'),str(O/'actual.cpp'),str(S/'Libraries/LibGC/Root.cpp'),'-o',str(O/'actual')]
(O/'command.json').write_text(json.dumps(command,indent=2)+'\n')
with(O/'compile.log').open('wb')as log:r=subprocess.run(command,stdout=log,stderr=subprocess.STDOUT)
if r.returncode:raise SystemExit(r.returncode)
results={}
for case in ['pending','runnable','cancel','cancel-runnable','live','other','running','running-requeue','duplicate','salvageable']:
 with(O/(case+'.log')).open('wb')as log:r=subprocess.run([str(O/'actual'),case],stdout=log,stderr=subprocess.STDOUT)
 results[case]=r.returncode
(O/'results.json').write_text(json.dumps({'original':a.original,'results':results},indent=2)+'\n');print(json.dumps(results))
expected={case:(1 if a.original and case in ['pending','runnable','duplicate']else 19 if a.original and case=='running-requeue'else 16 if a.original and case=='other'else 0)for case in results}
if results!=expected:raise SystemExit('unexpected lifecycle outcome: '+str(results))

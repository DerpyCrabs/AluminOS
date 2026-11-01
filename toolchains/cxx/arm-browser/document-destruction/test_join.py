"""Native099 destruction/FIFO regression on typed ports, not a live-site claim.

Compiles unchanged production destroy, child enumeration, navigable lookup,
fully-active, Task and TaskQueue bodies with real Root/GCFunction/AK ownership.
Unrelated documentless rendering tasks continue; task runnability is not waived.
Usage: python3 -B test_join.py SOURCE PREPARATION_MANIFEST FRESH_OUTPUT [--original]
"""
import pathlib,json,hashlib,shutil,argparse,importlib.util,subprocess
parser=argparse.ArgumentParser(description=__doc__);parser.add_argument('source',type=pathlib.Path);parser.add_argument('manifest',type=pathlib.Path);parser.add_argument('output',type=pathlib.Path);parser.add_argument('--original',action='store_true');a=parser.parse_args();S=a.source.resolve();O=a.output.absolute()
if O.exists()or O.resolve()!=O or O.is_relative_to(S)or not any(n in O.parts for n in ['target','artifacts']):raise ValueError('fresh external ignored fixture output required')
O.mkdir(parents=True)
pins=json.loads(a.manifest.read_text())['files'];used={}
def src(n):
 p=S/n;h=hashlib.sha256(p.read_bytes()).hexdigest();v=pins['work/native-source/ladybird/'+n];assert h==(v if isinstance(v,str)else v['sha256']);used[n]=h;return p.read_text()
def block(s,signature):
 a=s.index(signature);i=s.index('{',a)+1;depth=1
 while depth:depth+=(s[i]=='{')-(s[i]=='}');i+=1
 return s[a:i]
d=src('Libraries/LibWeb/DOM/Document.cpp');
if not a.original:
 spec=importlib.util.spec_from_file_location('joined_document_recipe',pathlib.Path(__file__).with_name('prepare.py'));recipe=importlib.util.module_from_spec(spec);spec.loader.exec_module(recipe);original={name:src('Libraries/LibWeb/'+name)for name in recipe.inherited().PINS};d=recipe.transform(original)['DOM/Document.cpp']
n=src('Libraries/LibWeb/HTML/Navigable.cpp');c=src('Libraries/LibWeb/HTML/NavigableContainer.cpp');t=src('Libraries/LibWeb/HTML/EventLoop/Task.cpp');q=src('Libraries/LibWeb/HTML/EventLoop/TaskQueue.cpp');e=src('Libraries/LibWeb/HTML/EventLoop/EventLoop.cpp');src('Libraries/LibGC/Root.cpp');src('Libraries/LibGC/Root.h');src('Libraries/LibGC/Function.h')
(O/'include/LibGC').mkdir(parents=True);(O/'include/LibGC/Export.h').write_text('#pragma once\n#define GC_API\n')
# Typed ports only; production scheduling, child enumeration, destroy bodies,
# active-document resolution and Task::is_runnable are inserted unchanged.
(O/'include/LibGC/Cell.h').write_text('''#pragma once
#include <LibGC/Ptr.h>
#include <vector>
#define GC_CELL(C,B) public:using Base=B;friend class GC::Heap;
#define GC_DECLARE_ALLOCATOR(C)
#define GC_DEFINE_ALLOCATOR(C) void allocator_marker(C*)
namespace GC{class Heap;extern Heap*current_heap;class Cell{public:struct Visitor{template<class T>void visit(T const&){}template<class T>void visit_possible_values(T const&){}};Cell():h(*current_heap){}Cell(Heap&v):h(v){}virtual~Cell()=default;Heap&heap(){return h;}virtual void visit_edges(Visitor&){};private:Heap&h;};}
''')
(O/'include/LibGC/Heap.h').write_text('''#pragma once
#include <LibGC/Cell.h>
#include <AK/Badge.h>
#include <unordered_set>
namespace GC{class RootImpl;class Heap{public:std::unordered_set<RootImpl*>roots;void did_create_root(AK::Badge<RootImpl>,RootImpl&r){roots.insert(&r);}void did_destroy_root(AK::Badge<RootImpl>,RootImpl&r){roots.erase(&r);}template<class T,class...A>Ref<T>allocate(A&&...a){return *new T(static_cast<A&&>(a)...);}};}
''')
head=r'''#include <LibGC/Root.h>
#include <LibGC/Heap.h>
#include <LibGC/Function.h>
#include <AK/Vector.h>

#include <cstdio>
#include <cstdlib>
#include <memory>
#include <string>
namespace GC{Heap*current_heap;}
extern "C" void ak_verification_failed(char const*s){fprintf(stderr,"VERIFY %s\n",s);abort();}
extern "C" void ak_assertion_failed(char const*s){ak_verification_failed(s);}
extern "C" bool ak_colorize_output(){return false;}
extern "C" void ak_trap(){abort();}
namespace AK{void vout(FILE*,StringView,TypeErasedFormatParams&,bool){}void StandardFormatter::parse(TypeErasedFormatParams&,FormatParser&){}ErrorOr<void>Formatter<Error>::format(FormatBuilder&,Error const&){return{};}}
#define IGNORE_USE_IN_ESCAPING_LAMBDA
char const*operator""_string(char const*s,size_t){return s;}
template<class...T>void dbgln(char const*,T const&...){ }
namespace Core{template<class T>struct Promise{static auto construct(){return std::make_shared<Promise>();}void resolve(T){}};}
namespace JS{using Object=GC::Cell;}
namespace Web{namespace DOM{struct Document;}namespace HTML{struct Window;struct NavigableContainer;struct Navigable;struct Task;struct EventLoop;}
namespace Platform{struct Timer:GC::Cell{bool active=false;GC::Ptr<GC::Function<void()>>callback;static inline unsigned created=0,starts=0,stops=0;static inline std::vector<Timer*>instances;static GC::Ref<Timer>create_single_shot(GC::Heap&h,int ms,GC::Ref<GC::Function<void()>>f){if(ms!=15000)abort();auto t=h.allocate<Timer>();t->callback=f;++created;instances.push_back(t.ptr());return t;}void start(){++starts;active=true;}void stop(){++stops;active=false;}};}
namespace HTML{
struct Window:JS::Object{DOM::Document*doc{};DOM::Document&associated_document(){return *doc;}};
using TaskID=unsigned;
struct Task:GC::Cell{enum class Source{NavigationAndTraversal,Rendering,Microtask};Source src;GC::Ptr<DOM::Document const>m_document;GC::Ref<GC::Function<void()>>steps;Task(Source s,GC::Ptr<DOM::Document const>d,GC::Ref<GC::Function<void()>>f):src(s),m_document(d),steps(f){}static GC::Ref<Task>create(int,Source s,GC::Ptr<DOM::Document>d,GC::Ref<GC::Function<void()>>f){return GC::current_heap->allocate<Task>(s,d,f);}bool is_runnable()const;Source source()const{return src;}DOM::Document const*document()const{return m_document.ptr();}TaskID id()const{return 1;}void execute(){steps->function()();}};
struct TaskQueue{Vector<GC::Ref<Task>>m_tasks;EventLoop*m_event_loop;void add(GC::Ref<Task>);GC::Ptr<Task>take_first_runnable();bool has_runnable_tasks()const;void remove_tasks_matching(Function<bool(Task const&)>filter);};
struct EventLoop{TaskQueue q{.m_event_loop=this},micro{.m_event_loop=this};int scheduled=0;bool paused=false;bool execution_paused()const{return paused;}bool running_rendering_task()const{return false;}void schedule(){++scheduled;}TaskQueue&task_queue(){return q;}TaskQueue&microtask_queue(){return micro;}int vm(){return 0;}};
EventLoop&main_thread_event_loop(){static EventLoop l;return l;}struct Agent{EventLoop*event_loop=&main_thread_event_loop();};Agent&relevant_agent(JS::Object&){static Agent a;return a;}
TaskID queue_a_task(Task::Source,GC::Ptr<EventLoop>,GC::Ptr<DOM::Document>,GC::Ref<GC::Function<void()>>);TaskID queue_global_task(Task::Source,JS::Object&,GC::Ref<GC::Function<void()>>);
struct State{GC::Ptr<DOM::Document>d;struct Nested{std::string id;};Vector<Nested>nested;void set_document(decltype(nullptr)){d=nullptr;}auto&nested_histories(){return nested;}};struct Entry{State s;State*document_state(){return &s;}};
struct Navigable:GC::Cell{Entry entry;Navigable*up{};NavigableContainer*owner{};bool destroyed=false;std::string ident;GC::Ptr<DOM::Document>active_document(){return entry.s.d;}Window*active_window();NavigableContainer*container()const{return owner;}Navigable*parent(){return up;}Navigable*traversable_navigable()const{auto*n=const_cast<Navigable*>(this);while(n->up)n=n->up;return n;}bool is_top_level_traversable()const{return !up;}GC::Ptr<DOM::Document>container_document()const;static GC::Ptr<Navigable>navigable_with_active_document(GC::Ref<DOM::Document>);Entry*active_session_history_entry(){return &entry;}bool has_been_destroyed(){return destroyed;}void set_has_been_destroyed(){destroyed=true;}void inform_the_navigation_api_about_child_navigable_destruction(){}std::string id(){return ident;}template<class F>void append_session_history_traversal_steps(F){}void update_for_navigable_creation_or_destruction(){}};
struct NavSet:Vector<GC::Ref<Navigable>>{void remove(Navigable&n){remove_first_matching([&](auto v){return v.ptr()==&n;});}};NavSet&all_navigables(){static NavSet v;return v;}
struct NavigableContainer:GC::Cell{DOM::Document*doc{};Navigable*content{};bool connected=true;unsigned order=0;static Vector<NavigableContainer*>&all_instances(){static Vector<NavigableContainer*>v;return v;}DOM::Document&document(){return *doc;}GC::Ptr<Navigable>content_navigable(){return content;}GC::Ptr<Navigable>navigable();bool is_before(NavigableContainer&b){return order<b.order;}void destroy_the_child_navigable();GC::Ptr<Navigable>m_content_navigable;GC::Heap&heap(){return GC::Cell::heap();}};
struct MessagePort{template<class F>static void for_each_message_port(F){}void disentangle(){}};
}
namespace DOM{struct Page{void navigable_document_destroyed(decltype(nullptr),HTML::Navigable&){}};struct Document:GC::Cell{HTML::Window win;Page pg;bool m_salvageable=true,m_has_been_destroyed=false;void*m_browsing_context{};unsigned destroys=0;Document(){win.doc=this;}GC::Ptr<HTML::Navigable>navigable()const{return HTML::Navigable::navigable_with_active_document(*const_cast<Document*>(this));}bool is_temporary_document_for_fragment_parsing()const{return false;}bool has_been_browsing_context_associated()const{return true;}bool is_fully_active()const;bool has_been_destroyed()const{return m_has_been_destroyed;}bool is_ancestor_of(HTML::NavigableContainer const&c){return c.doc==this&&c.connected;}Vector<GC::Root<HTML::Navigable>>document_tree_child_navigables();void abort(){}void run_unloading_cleanup_steps(){++destroys;}void make_unsalvageable(char const*){m_salvageable=false;}void destroy();void destroy_a_document_and_its_descendants(GC::Ptr<GC::Function<void()>> = {});Page&page(){return pg;}};}
namespace HTML{Window*Navigable::active_window(){return &active_document()->win;}GC::Ptr<Navigable>NavigableContainer::navigable(){return doc->navigable();}JS::Object&relevant_global_object(DOM::Document&d){return d.win;}JS::Object&relevant_global_object(MessagePort&){abort();}}
template<class T>T*as_if(JS::Object&v){return static_cast<T*>(&v);} }
'''
parts='namespace Web::HTML{'+block(n,'GC::Ptr<Navigable> Navigable::navigable_with_active_document')+'\n'+block(n,'GC::Ptr<DOM::Document> Navigable::container_document() const')+'\n'+block(t,'bool Task::is_runnable() const')+'\n'+block(q,'void TaskQueue::add')+'\n'+block(q,'GC::Ptr<Task> TaskQueue::take_first_runnable')+'\n'+block(q,'bool TaskQueue::has_runnable_tasks')+'\n'+block(q,'void TaskQueue::remove_tasks_matching')+'\n'+block(e,'TaskID queue_a_task')+'\n'+block(e,'TaskID queue_global_task')+'\n'+block(c,'void NavigableContainer::destroy_the_child_navigable')+'}\nnamespace Web::DOM{using HTML::relevant_global_object;using HTML::queue_global_task;'+block(d,'bool Document::is_fully_active() const')+'\n'+block(d,'Vector<GC::Root<HTML::Navigable>> Document::document_tree_child_navigables()')+'\n'+block(d,'void Document::destroy()')+'\n'+block(d,'struct DocumentDestructionState :')+';\n'+block(d,'void Document::destroy_a_document_and_its_descendants')+'}\n'
# Only source-required mutable member alias; both names denote the same native
# content slot. The producer below mirrors ordinary iframe removal.
head=head.replace('Navigable*content{};','') .replace('return content;','return m_content_navigable;')
main=r'''int main(int argc,char**argv){using namespace Web;GC::Heap heap;GC::current_heap=&heap;DOM::Document top,a,b,c,other_top,other_child;HTML::Navigable nt,na,nb,nc,nother,nother_child;nt.entry.s.d=&top;na.entry.s.d=&a;nb.entry.s.d=&b;nc.entry.s.d=&c;na.up=&nt;nb.up=&na;nc.up=&nb;HTML::NavigableContainer fa,fb,fc,fx;fa.doc=&top;fb.doc=&a;fc.doc=&b;fa.m_content_navigable=&na;fb.m_content_navigable=&nb;fc.m_content_navigable=&nc;na.owner=&fa;nb.owner=&fb;nc.owner=&fc;for(auto*f:{&fa,&fb,&fc})HTML::NavigableContainer::all_instances().append(f);for(auto*n:{&nt,&na,&nb,&nc})HTML::all_navigables().append(*n);std::string mode=argc>1?argv[1]:"detached";bool detached=mode!="connected"&&mode!="other";unsigned after_calls=0,runs=0,render_runs=0,queue_peak=0;auto&loop=HTML::main_thread_event_loop();
auto tick=[&]{if(auto t=loop.q.take_first_runnable()){t->execute();++runs;}HTML::queue_a_task(HTML::Task::Source::Rendering,&loop,nullptr,GC::create_function(heap,[&]{++render_runs;}));if(loop.q.m_tasks.size()>queue_peak)queue_peak=loop.q.m_tasks.size();};
if(detached){fa.connected=false;fa.destroy_the_child_navigable();if(!na.has_been_destroyed()||!a.is_fully_active()||!b.is_fully_active()||!c.is_fully_active())return 10;}
if(mode=="inflight")tick();
if(mode=="drained")for(unsigned i=0;i<128;++i)tick();
if(mode=="other"){nother.entry.s.d=&other_top;nother_child.entry.s.d=&other_child;nother_child.up=&nother;fx.doc=&other_top;fx.connected=false;fx.m_content_navigable=&nother_child;nother_child.owner=&fx;HTML::all_navigables().append(nother);HTML::all_navigables().append(nother_child);HTML::NavigableContainer::all_instances().append(&fx);fx.destroy_the_child_navigable();}
top.destroy_a_document_and_its_descendants(GC::create_function(heap,[&]{++after_calls;}));
if(mode=="other"&&loop.q.m_tasks.last()->document()!=&a)return 11;
if(mode=="paused"||mode=="timeout"){loop.paused=true;auto size=loop.q.m_tasks.size();auto schedule=loop.scheduled;for(unsigned i=0;i<32;++i)if(loop.q.take_first_runnable()||loop.q.has_runnable_tasks())return 12;if(loop.q.m_tasks.size()!=size||loop.scheduled!=schedule||after_calls)return 13;
if(mode=="timeout"){for(auto*t:Platform::Timer::instances)if(t->active)t->callback->function()();if(after_calls||top.destroys||a.destroys||b.destroys||c.destroys)return 14;}loop.paused=false;}
for(unsigned i=0;i<256;++i)tick();unsigned blocked=0;for(auto&t:loop.q.m_tasks)if(!t->is_runnable())++blocked;auto scheduled=loop.scheduled;for(unsigned i=0;i<16;++i)tick();if(loop.scheduled!=scheduled+16)return 15; // exactly the unrelated render stream, no remaining retry jobs.
if(mode=="other"&&(!other_top.is_fully_active()||other_top.destroys))return 16;
printf("case=%s after=%u destroyed=[%u,%u,%u,%u] blocked=%u render_runs=%u runnable=%d timer_created=%u starts=%u stops=%u queue_peak=%u\n",mode.c_str(),after_calls,top.destroys,a.destroys,b.destroys,c.destroys,blocked,render_runs,loop.q.has_runnable_tasks(),Platform::Timer::created,Platform::Timer::starts,Platform::Timer::stops,queue_peak);
if(after_calls!=1)return 17;return top.destroys==1&&a.destroys==1&&b.destroys==1&&c.destroys==1&&!blocked&&Platform::Timer::starts==Platform::Timer::stops?0:1;}
'''
(O/'actual.cpp').write_text(head+parts+main);(O/'source-pins.json').write_text(json.dumps(used,indent=2)+'\n');print(O)

command=['clang++','-std=c++23','-O0','-Wno-unqualified-std-cast-call','-Wno-user-defined-literals','-I'+str(O/'include'),'-I'+str(S),'-I'+str(S/'Libraries'),str(O/'actual.cpp'),str(S/'Libraries/LibGC/Root.cpp'),'-o',str(O/'actual')]
(O/'command.json').write_text(json.dumps(command,indent=2)+'\n')
with(O/'compile.log').open('wb')as log:r=subprocess.run(command,stdout=log,stderr=subprocess.STDOUT)
if r.returncode:raise SystemExit(r.returncode)
results={}
for case in ['detached','inflight','drained','connected','other','paused','timeout']:
 with(O/(case+'.log')).open('wb')as log:r=subprocess.run([str(O/'actual'),case],stdout=log,stderr=subprocess.STDOUT)
 results[case]=r.returncode
(O/'results.json').write_text(json.dumps({'original':a.original,'results':results},indent=2)+'\n');print(json.dumps(results))
expected={case:(1 if a.original and case in ['detached','inflight','paused','timeout']else 0)for case in results}
if results!=expected:raise SystemExit('unexpected destruction outcome: '+str(results))

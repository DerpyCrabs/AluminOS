// Instrumented boundaries around extracted production teardown, not a GC implementation.
#include <algorithm>
#include <cassert>
#include <cstdint>
#include <deque>
#include <functional>
#include <iostream>
#include <map>
#include <optional>
#include <set>
#include <string>
#include <utility>
#include <vector>
using u64=uint64_t;using u32=uint32_t;using std::move;
#define VERIFY(x) assert(x)
#define VERIFY_NOT_REACHED() assert(false)
#define IGNORE_USE_IN_ESCAPING_LAMBDA
static std::vector<std::string> events;
template<class... T>void dbgln(char const*,T const&...){ }
constexpr char const* operator""_string(char const* p,size_t){return p;}
struct Heap;
namespace GC {
template<class T>struct Ptr {
 T* p=nullptr;Ptr()=default;Ptr(std::nullptr_t){};Ptr(T* v):p(v){};Ptr(T& v):p(&v){}
 template<class U>Ptr(Ptr<U> v):p(v.ptr()){}
 T* operator->()const{return p;}T& operator*()const{return *p;}T* ptr()const{return p;}
 explicit operator bool()const{return p!=nullptr;}
};
template<class A,class B>bool operator==(Ptr<A> a,Ptr<B> b){return a.ptr()==b.ptr();}
template<class A,class B>bool operator==(Ptr<A> a,B* b){return a.ptr()==b;}
template<class A,class B>bool operator!=(Ptr<A> a,B* b){return !(a==b);}
template<class T>using Ref=Ptr<T>;template<class T>using Root=Ptr<T>;
template<class T>Root<T>make_root(Ptr<T> p){return p;}
template<class>struct Function {std::function<void()> f;std::function<void()>& function(){return f;}};
template<class F>Ptr<Function<void()>>create_function(Heap&,F f){return new Function<void()>{f};}
template<class T>struct Weak:Ptr<T>{using Ptr<T>::Ptr;explicit operator bool()const{return this->p&&this->p->alive;}};
}
template<class T>struct Vector:std::vector<T> {
 using std::vector<T>::vector;void append(T v){this->push_back(v);}bool is_empty()const{return this->empty();}
 void remove(size_t i){this->erase(this->begin()+i);}
};
struct Ids:std::set<u64>{void set(u64 id){insert(id);}void remove(u64 id){erase(id);}Vector<u64>values()const{Vector<u64> r;for(auto n:*this)r.append(n);return r;}};
namespace Web {class Page;namespace DOM{class Document;struct DocumentDestructionState;}namespace HTML{class Navigable;class TraversableNavigable;class Task;class WindowOrWorkerGlobalScopeMixin;}namespace Fetch::Infrastructure{struct FetchController;}}
struct Timer{bool running=true;void stop(){running=false;}void start(){running=true;}};
struct Heap {int collections=0;bool enabled=true;template<class T,class...A>GC::Ptr<T>allocate(A&&...args){return new T(std::forward<A>(args)...);}void collect_garbage();};
static Heap heap_instance;
struct VM{Heap& heap(){return heap_instance;}};static VM vm_instance;
namespace Web::Bindings{VM& main_thread_vm(){return vm_instance;}}
namespace Web::HTML {
using TaskID=u64;
class WindowOrWorkerGlobalScopeMixin {
public:DOM::Document* doc=nullptr;struct Entry{GC::Ptr<Timer> value;};Vector<Entry>m_timers;
 enum class AffectedAnyWebSockets{No,Yes};AffectedAnyWebSockets make_disappear_all_web_sockets(){return AffectedAnyWebSockets::No;}
 void forcibly_close_all_event_sources(){}void clear_map_of_active_timers();DOM::Document& associated_document(){return *doc;}
};using Window=WindowOrWorkerGlobalScopeMixin;
struct BrowsingContext{bool removed=false;void remove(){removed=true;}};
struct DocumentState{GC::Ptr<DOM::Document>doc;void set_document(GC::Ptr<DOM::Document> d){doc=d;}};
struct HistoryEntry{DocumentState state;GC::Ptr<DOM::Document>document(){return state.doc;}DocumentState*document_state(){return &state;}};
class Navigable {
public:GC::Ptr<DOM::Document>doc;GC::Ptr<DOM::Document>container;GC::Ptr<TraversableNavigable>top;GC::Ptr<HistoryEntry>entry;bool alive=true;
 GC::Ptr<DOM::Document>active_document(){return doc;}GC::Ptr<HistoryEntry>active_session_history_entry(){return entry;}
 GC::Ptr<TraversableNavigable>traversable_navigable(){return top;}GC::Ptr<DOM::Document>container_document(){return container;}
 GC::Ptr<Window>active_window();
};
struct Navigables:Vector<GC::Ptr<Navigable>>{void remove(Navigable& n){std::erase_if(*this,[&](auto p){return p.ptr()==&n;});}};
static Navigables navigables;Navigables&all_navigables(){return navigables;}
struct TopSet{void remove(TraversableNavigable*){}};TopSet&user_agent_top_level_traversable_set(){static TopSet s;return s;}
class TraversableNavigable:public Navigable {
public:Page* owner=nullptr;GC::Ptr<BrowsingContext>context;Vector<GC::Ptr<HistoryEntry>>m_session_history_entries;bool destroyed=false;
 bool is_top_level_traversable(){return true;}GC::Ptr<BrowsingContext>active_browsing_context(){return context;}Page& page(){return *owner;}
 void set_has_been_destroyed(){destroyed=true;}void destroy_top_level_traversable();
};
struct NavigableContainer{DOM::Document* owner=nullptr;GC::Ptr<Navigable>content;DOM::Document&document(){return *owner;}GC::Ptr<Navigable>content_navigable(){return content;}
 static Vector<GC::Ptr<NavigableContainer>>&all_instances(){static Vector<GC::Ptr<NavigableContainer>>v;return v;}};
class Task {
public:enum class Source{NavigationAndTraversal,Networking,TimerTask};u64 m_id=0;GC::Ptr<DOM::Document const>m_document;GC::Ptr<GC::Function<void()>>m_steps;
 u64 id()const{return m_id;}DOM::Document const*document()const{return m_document.ptr();}bool is_runnable()const;
};
struct TaskQueue{Vector<GC::Ptr<Task>>tasks;template<class F>void remove_tasks_matching(F f){std::erase_if(tasks,[&](auto t){return f(*t);});}};
struct EventLoop{TaskQueue queue;TaskQueue&task_queue(){return queue;}};static EventLoop loop;EventLoop&main_thread_event_loop(){return loop;}
static u64 next_task=1;
void queue_global_task(Task::Source,Window& w,GC::Ptr<GC::Function<void()>> f){loop.queue.tasks.append(new Task{next_task++,&w.associated_document(),f});}
struct MessagePort{Window*window=nullptr;void disentangle(){}template<class F>static void for_each_message_port(F){}};
}
namespace Web::DOM {
struct Parser{void abort(){}};
class Document {
public:Web::Page* m_page=nullptr;GC::Ptr<HTML::BrowsingContext>m_browsing_context;GC::Ptr<HTML::Navigable>nav;HTML::Window window;bool m_salvageable=true,m_has_been_destroyed=false,m_active_parser_was_aborted=false;std::optional<int>m_navigation_id;
 Vector<GC::Root<HTML::Navigable>>children;int destroys=0;
 Document(){window.doc=this;}Heap&heap(){return heap_instance;}bool has_been_destroyed()const{return m_has_been_destroyed;}
 bool is_fully_active()const;GC::Ptr<HTML::Navigable>navigable()const{return m_browsing_context&&!m_browsing_context->removed?nav:nullptr;}
 Web::Page&page(){return *m_page;}GC::Ptr<Parser>active_parser(){return nullptr;}
 void make_unsalvageable(char const*){m_salvageable=false;}Vector<GC::Root<HTML::Navigable>>document_tree_child_navigables(){return children;}
 void abort();void destroy();void run_unloading_cleanup_steps();void destroy_a_document_and_its_descendants(GC::Ptr<GC::Function<void()>> after={});
};
HTML::Window&relevant_global_object(Document& d){return d.window;}HTML::Window&relevant_global_object(GC::Ptr<Document>d){return d->window;}
struct DocumentDestructionState {
 size_t remaining_children;GC::Ref<Document>document;GC::Ptr<GC::Function<void()>>after_all;GC::Ptr<Timer>timeout;
 DocumentDestructionState(GC::Ref<Document>d,size_t n,GC::Ptr<GC::Function<void()>>f):remaining_children(n),document(d),after_all(f),timeout(new Timer){}
 Heap&heap(){return heap_instance;}void increment_destroyed();
};
}
namespace Web::HTML {GC::Ptr<Window>Navigable::active_window(){return &doc->window;}}
namespace Web::HTML {Window&relevant_global_object(MessagePort& p){return *p.window;} Window&relevant_global_object(DOM::Document&d){return d.window;}}
template<class T,class U>bool is(U const&){return true;}template<class T,class U>T&as(U& u){return static_cast<T&>(u);}
namespace Web::FileAPI{void run_unloading_cleanup_steps(DOM::Document&) {}}
namespace Web::Fetch::Infrastructure {
struct FetchAlgorithms{static GC::Ptr<FetchAlgorithms>create(VM&,std::initializer_list<int>){return new FetchAlgorithms;}};
struct FetchParams{void set_algorithms(GC::Ptr<FetchAlgorithms>) {}};
struct PendingRequest{void stop(){}};
struct Ongoing:Vector<std::pair<u64,u64>>{template<class F>size_t remove_all_matching(F f){auto size=this->size();std::erase_if(*this,[&](auto pair){return f(pair.first,pair.second);});return size-this->size();}};
struct FetchController{enum class State{Running,Stopped};State m_state=State::Running;Ongoing m_ongoing_fetch_tasks;GC::Ptr<FetchParams>m_fetch_params;GC::Ptr<PendingRequest>m_pending_request;
 VM&vm(){return vm_instance;}void stop_request(){if(m_pending_request){m_pending_request->stop();m_pending_request=nullptr;}}void stop_fetch();};
}
namespace Web::HTML {
struct FetchRecord{GC::Ptr<Fetch::Infrastructure::FetchController>controller;auto fetch_controller(){return controller;}};
struct Settings{Vector<FetchRecord>records;auto&fetch_group(){return records;}};
static std::map<DOM::Document*,Settings>settings;Settings&relevant_settings_object(DOM::Document&d){return settings[&d];}
}
class ShellView;
namespace Web{class Page {
public:ShellView*pc=nullptr;HTML::TraversableNavigable*top=nullptr;
 bool top_level_traversable_is_initialized(){return top!=nullptr;}GC::Ptr<HTML::TraversableNavigable>top_level_traversable(){return top;}
 ShellView&client(){return *pc;}void navigable_document_destroyed(int,HTML::Navigable&n){n.doc=nullptr;}
};}
struct Interaction{enum{Blur};int run(int){return 0;}};using InteractionState=Interaction;
class ShellView {
public:u64 m_id=1;bool m_open=true;Vector<int>m_inputs;GC::Ptr<Interaction>m_interaction;GC::Ptr<Timer>m_paint_refresh_timer;GC::Ptr<Web::Page>m_page;GC::Weak<Web::HTML::Navigable>m_retiring_navigable;Ids m_network_requests;
 void* m_front=nullptr;void*m_back=nullptr;std::function<void()>on_error,on_input_finished,on_title,on_url;
 Heap& heap(){return heap_instance;}void close();u64 id(){return m_id;}bool rendering_retired(){return !m_open&&!m_retiring_navigable;}void page_did_close_top_level_traversable(){events.push_back("traversable-destroyed");}
};
static Vector<GC::Root<ShellView>>views,retired_views;static Ids pending_keys,retirement_barriers,stopped_views;static bool collection_requested=false;static int64_t next_collection_ms=0,current_ms=0;
static int native_finishes=0,native_cancels=0,active_callback_holds=0;static bool accept_barrier=true;static std::deque<std::function<void()>>owner_queue;
void aluminos_browser_v1_assert_owner_thread(){}constexpr int ALUMINOS_BROWSER_NETWORK_CANCELLED=6;
void aluminos_browser_v1_request_cancel(u64){++native_cancels;}
void aluminos_browser_v1_response_finish(u64 id,int error){assert(error==6);++native_finishes;for(auto view:views)view->m_network_requests.remove(id);}
using AluminosBrowserTask=std::function<void()>;
namespace AluminOSBrowser{template<class F>AluminosBrowserTask owned_task(F f){return f;}}
u32 aluminos_shell_schedule_retirement_v1(AluminosBrowserTask task){if(!accept_barrier){events.push_back("barrier-rejected");return 0;}owner_queue.push_back(move(task));return 1;}
namespace AK{struct MonotonicTime{static MonotonicTime now(){return {};}int64_t milliseconds(){return current_ms;}};}
#include "upstream.inc"
#include "close.inc"
#include "embedding.inc"
static int tasks_for(Web::Page*page){int n=0;for(auto t:Web::HTML::loop.queue.tasks)if(t->m_document&&t->m_document->m_page==page)++n;return n;}
static std::vector<Web::DOM::Document*>documents;
void Heap::collect_garbage(){++collections;if(!enabled)return;for(auto v:retired_views){auto nav=v->m_retiring_navigable.p;if(!nav)continue;auto page=static_cast<Web::HTML::TraversableNavigable*>(nav)->owner;bool timers=false;for(auto d:documents)if(d->m_page==page&&!d->window.m_timers.empty())timers=true;if(static_cast<Web::HTML::TraversableNavigable*>(nav)->destroyed&&!tasks_for(page)&&!timers&&!active_callback_holds)nav->alive=false;}}
static void drain_html(){for(int turns=0;turns<100;++turns){auto&tasks=Web::HTML::loop.queue.tasks;auto it=std::find_if(tasks.begin(),tasks.end(),[](auto t){return t->is_runnable();});if(it==tasks.end())return;auto task=*it;tasks.erase(it);task->m_steps->function()();}assert(false&&"unbounded fixture task drain");}
static void collect(){current_ms+=250;aluminos_shell_v1_collect_retired_at_boundary();}
static void drain_owner(){while(!owner_queue.empty()){auto f=move(owner_queue.front());owner_queue.pop_front();f();}}
struct Scenario {
 Web::Page page;ShellView view;Interaction interaction;Web::HTML::BrowsingContext topctx,childctx;Web::HTML::TraversableNavigable top;Web::HTML::Navigable child;Web::HTML::HistoryEntry topentry,childentry;Web::DOM::Document parent,descendant;Web::HTML::NavigableContainer container;Web::Fetch::Infrastructure::FetchController controller;
 Scenario(bool nested,u64 identity=1){
  view.m_id=identity;
  page.pc=&view;page.top=&top;view.m_page=&page;view.m_interaction=&interaction;view.m_network_requests.set(437+(identity-1)*1000);views.append(&view);
  top.owner=&page;top.top=&top;top.context=&topctx;top.doc=&parent;top.entry=&topentry;topentry.state.doc=&parent;top.m_session_history_entries.append(&topentry);
  parent.m_page=&page;parent.m_browsing_context=&topctx;parent.nav=&top;documents.push_back(&parent);Web::HTML::navigables.append(&top);
  Web::HTML::settings[&parent].records.append({&controller});
  if(nested){child.top=&top;child.doc=&descendant;child.container=&parent;child.entry=&childentry;childentry.state.doc=&descendant;descendant.m_page=&page;descendant.m_browsing_context=&childctx;descendant.nav=&child;parent.children.append(&child);documents.push_back(&descendant);Web::HTML::navigables.append(&child);container.owner=&parent;container.content=&child;Web::HTML::NavigableContainer::all_instances().append(&container);
   descendant.window.m_timers.append({new Timer});Web::HTML::queue_global_task(Web::HTML::Task::Source::TimerTask,descendant.window,GC::create_function(heap_instance,[]{events.push_back("child-task-ran");}));}
 }
};
int main(int argc,char**argv){assert(argc==2);std::string mode=argv[1];bool nested=mode=="descendant"||mode=="descendant-order";Scenario s(nested);std::optional<Scenario>foreign;if(mode=="foreign")foreign.emplace(true,2);
 if(mode=="no-document"){s.top.doc=nullptr;s.topentry.state.doc=nullptr;}
 if(mode=="inactive")s.topctx.removed=true;
 assert(aluminos_shell_v1_close(1)==0);assert(!s.view.m_open&&!s.view.m_page);assert(native_cancels==1&&native_finishes==1);assert(s.controller.m_state==(mode=="no-document"?Web::Fetch::Infrastructure::FetchController::State::Running:Web::Fetch::Infrastructure::FetchController::State::Stopped));
 if(mode=="descendant-order"){
  // Destroying the top-level first makes the async child destruction task unrunnable.
  s.top.destroy_top_level_traversable();drain_html();collect();assert(!stopped_views.contains(1));return !s.descendant.has_been_destroyed()?0:2;
 }
 if(mode=="async-boundary"){collect();assert(!s.top.destroyed&&!s.view.rendering_retired()&&owner_queue.empty());}
 drain_html();
 if(mode=="fifo")owner_queue.push_back([]{assert(!stopped_views.contains(1));events.push_back("presentation-before-barrier");});
 if(mode=="descendant"){
  if(!s.descendant.has_been_destroyed()||!s.descendant.window.m_timers.empty()||tasks_for(&s.page)){collect();assert(heap_instance.collections==1&&!active_callback_holds&&!s.view.rendering_retired()&&owner_queue.empty());for(auto task:Web::HTML::loop.queue.tasks)if(task->m_document&&task->m_document->m_page==&s.page)assert(!task->is_runnable());std::cerr<<"DESCENDANT RETAINED: destroyed="<<s.descendant.has_been_destroyed()<<" tasks="<<tasks_for(&s.page)<<" timers="<<s.descendant.window.m_timers.size()<<" native-finish="<<native_finishes<<" callbacks="<<active_callback_holds<<" collections="<<heap_instance.collections<<" barrier="<<retirement_barriers.contains(1)<<"\n";return 42;}
 }
 if(mode=="callback")active_callback_holds=1;
 if(mode=="collector")heap_instance.enabled=false;
 if(mode=="barrier")accept_barrier=false;
 collect();
 if(mode=="callback"){assert(heap_instance.collections==1&&owner_queue.empty()&&!s.view.rendering_retired());active_callback_holds=0;collect();}
 if(mode=="collector"){assert(heap_instance.collections==1&&owner_queue.empty()&&!s.view.rendering_retired());heap_instance.enabled=true;collect();}
 if(mode=="barrier"){assert(s.view.rendering_retired()&&owner_queue.empty()&&!retirement_barriers.contains(1)&&!stopped_views.contains(1));accept_barrier=true;collect();}
 assert(s.view.rendering_retired()&&retirement_barriers.contains(1)&&!stopped_views.contains(1));drain_owner();assert(stopped_views.contains(1)&&retired_views.empty());
 if(foreign){assert(foreign->view.m_open&&foreign->view.m_page&&!foreign->descendant.has_been_destroyed()&&foreign->descendant.window.m_timers.size()==1&&foreign->view.m_network_requests.size()==1);}
 std::cout<<"PASS "<<mode<<" native-cancel="<<native_cancels<<" native-finish="<<native_finishes<<" collections="<<heap_instance.collections<<"\n";
}

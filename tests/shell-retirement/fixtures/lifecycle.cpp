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
namespace Web {class Page;namespace DOM{class Document;struct DocumentDestructionState;}namespace HTML{class Navigable;class TraversableNavigable;class BrowsingContext;class BrowsingContextGroup;class WindowProxy;class Task;class WindowOrWorkerGlobalScopeMixin;}namespace Fetch::Infrastructure{struct FetchController;}}
struct Cell {
 struct Visitor {
  std::set<void*>seen;std::set<Web::HTML::Navigable*>navigables;
  void visit(GC::Ptr<Web::Page>);void visit(GC::Ptr<Web::HTML::BrowsingContext>);void visit(GC::Ptr<Web::HTML::BrowsingContextGroup>);void visit(GC::Ptr<Web::HTML::TraversableNavigable>);
  template<class T>void visit(GC::Ptr<T>){}template<class T>void visit(Vector<GC::Ptr<T>> const& values){for(auto p:values)visit(p);}
 };
 void visit_edges(Visitor&){}
};
namespace JS{using Cell=::Cell;}
struct Timer{bool running=true;void stop(){running=false;}void start(){running=true;}};
struct Heap {int collections=0;bool enabled=true;template<class T,class...A>GC::Ptr<T>allocate(A&&...args){return new T(std::forward<A>(args)...);}void collect_garbage();};
static Heap heap_instance;
namespace AluminOSShell{void collect_at_safepoint(Heap& heap){heap.collect_garbage();}}
struct RenderPulse{void remove(u64){}};static RenderPulse s_render_pulse;
struct VM{Heap& heap(){return heap_instance;}Vector<int> execution_context_stack(){return {};}};static VM vm_instance;
namespace Web::Bindings{VM& main_thread_vm(){return vm_instance;}}
namespace Web::HTML {
using TaskID=u64;
class WindowOrWorkerGlobalScopeMixin {
public:DOM::Document* doc=nullptr;struct Entry{GC::Ptr<Timer> value;};Vector<Entry>m_timers;
 enum class AffectedAnyWebSockets{No,Yes};AffectedAnyWebSockets make_disappear_all_web_sockets(){return AffectedAnyWebSockets::No;}
 void forcibly_close_all_event_sources(){}void clear_map_of_active_timers();DOM::Document& associated_document(){return *doc;}
};using Window=WindowOrWorkerGlobalScopeMixin;
template<class T>struct CellSet:Vector<GC::Ptr<T>> {
 void set(T& value){if(std::none_of(this->begin(),this->end(),[&](auto p){return p.ptr()==&value;}))this->append(&value);}
 void remove(T&value){std::erase_if(*this,[&](auto p){return p.ptr()==&value;});}
 bool contains(T&value){return std::any_of(this->begin(),this->end(),[&](auto p){return p.ptr()==&value;});}
};
class BrowsingContextGroup:public Cell {
public:using Base=Cell;GC::Ptr<Page>m_page;CellSet<BrowsingContext>m_browsing_context_set;
 explicit BrowsingContextGroup(GC::Ref<Page>);void append(BrowsingContext&);auto&browsing_context_set(){return m_browsing_context_set;}void visit_edges(Cell::Visitor&);
};
static CellSet<BrowsingContextGroup>groups;
auto&user_agent_browsing_context_group_set(){return groups;} // Ref registry, NOT an implicit GC root.
class BrowsingContext:public Cell {
public:using Base=Cell;GC::Ptr<Page>m_page;GC::Ptr<WindowProxy>m_window_proxy;GC::Ptr<BrowsingContextGroup>m_group;GC::Ptr<BrowsingContext>m_opener_browsing_context;int removals=0;
 BrowsingContextGroup*group(){return m_group.ptr();}void set_group(BrowsingContextGroup*g){m_group=g;if(!g){++removals;events.push_back("context-removed");}}
 bool is_top_level(){return true;}void remove();void visit_edges(Cell::Visitor&);
};
struct DocumentState{GC::Ptr<DOM::Document>doc;void set_document(GC::Ptr<DOM::Document> d){if(!d)events.push_back("document-cleared");doc=d;}};
struct HistoryEntry{DocumentState state;GC::Ptr<DOM::Document>document(){return state.doc;}DocumentState*document_state(){return &state;}};
class Navigable {
public:GC::Ptr<DOM::Document>container;GC::Ptr<TraversableNavigable>top;GC::Ptr<HistoryEntry>m_active_session_history_entry;bool alive=true;bool ongoing_navigation=true;
 void set_ongoing_navigation(std::nullptr_t){ongoing_navigation=false;}
 GC::Ptr<DOM::Document>active_document()const;GC::Ptr<BrowsingContext>active_browsing_context();GC::Ptr<HistoryEntry>active_session_history_entry(){return m_active_session_history_entry;}
 static GC::Ptr<Navigable>navigable_with_active_document(GC::Ref<DOM::Document>);
 GC::Ptr<TraversableNavigable>traversable_navigable(){return top;}GC::Ptr<DOM::Document>container_document(){return container;}
 GC::Ptr<Window>active_window();
};
struct Navigables:Vector<GC::Ptr<Navigable>>{void remove(Navigable& n){std::erase_if(*this,[&](auto p){return p.ptr()==&n;});}};
static Navigables navigables;Navigables&all_navigables(){return navigables;}
struct TopSet{void remove(TraversableNavigable*){}};TopSet&user_agent_top_level_traversable_set(){static TopSet s;return s;}
class TraversableNavigable:public Navigable {
public:Page* owner=nullptr;Vector<GC::Ptr<HistoryEntry>>m_session_history_entries;bool destroyed=false;
 bool is_top_level_traversable(){return true;}Page& page(){return *owner;}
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
class Node {
public:Document*m_document=nullptr;Document&document(){return *m_document;}Document const&document()const{return *m_document;}GC::Ptr<HTML::Navigable>navigable()const;
};
class Document:public Node {
public:Web::Page* m_page=nullptr;GC::Ptr<HTML::BrowsingContext>m_browsing_context;GC::Ptr<HTML::Navigable>nav;HTML::Window window;bool m_salvageable=true,m_has_been_destroyed=false,m_active_parser_was_aborted=false;std::optional<int>m_navigation_id;
 Vector<GC::Root<HTML::Navigable>>children;int destroys=0;
 Document(){window.doc=this;m_document=this;}Heap&heap(){return heap_instance;}bool has_been_destroyed()const{return m_has_been_destroyed;}
 bool is_fully_active()const;GC::Ptr<HTML::Navigable>cached_navigable(){return nav;}void set_cached_navigable(GC::Ptr<HTML::Navigable>n){nav=n;}GC::Ptr<HTML::BrowsingContext>browsing_context(){return m_browsing_context;}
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
namespace Web::HTML {GC::Ptr<Window>Navigable::active_window(){auto d=active_document();return d?&d->window:nullptr;}}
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
static std::function<void()>on_traversable_closed;
namespace Web{class Page:public Cell {
public:using Base=Cell;ShellView*pc=nullptr;GC::Ptr<HTML::TraversableNavigable>m_top_level_traversable;GC::Ptr<ShellView>m_client;GC::Ptr<Cell>m_window_rect_observer,m_on_pending_dialog_closed;Vector<GC::Ptr<Cell>>m_pending_clipboard_requests;
 bool top_level_traversable_is_initialized(){return bool(m_top_level_traversable);}GC::Ptr<HTML::TraversableNavigable>top_level_traversable(){return m_top_level_traversable;}
 ShellView&client(){return *pc;}void navigable_document_destroyed(int,HTML::Navigable&){}void visit_edges(JS::Cell::Visitor&);
};}
struct Interaction{enum{Blur};int run(int){return 0;}};using InteractionState=Interaction;
class ShellView {
public:u64 m_id=1;bool m_open=true;Vector<int>m_inputs;GC::Ptr<Interaction>m_interaction;GC::Ptr<Timer>m_paint_refresh_timer;GC::Ptr<Web::Page>m_page;GC::Weak<Web::HTML::Navigable>m_retiring_navigable;Ids m_network_requests;
 void* m_front=nullptr;void*m_back=nullptr;std::function<void()>on_error,on_input_finished,on_title,on_url;
 Heap& heap(){return heap_instance;}void close();u64 id(){return m_id;}bool rendering_retired(){return !m_open&&!m_retiring_navigable;}void page_did_close_top_level_traversable(){events.push_back("traversable-destroyed");if(on_traversable_closed)on_traversable_closed();}
};
static Vector<GC::Root<ShellView>>views,retired_views;static Ids pending_keys,retirement_barriers,stopped_views;static bool collection_requested=false,retirement_wake_pending=false;static int64_t next_collection_ms=0,current_ms=0;
static int native_finishes=0,native_cancels=0,active_callback_holds=0;static bool accept_barrier=true;static std::deque<std::function<void()>>owner_queue;
void aluminos_browser_v1_assert_owner_thread(){}constexpr int ALUMINOS_BROWSER_NETWORK_CANCELLED=6;
void aluminos_browser_v1_request_cancel(u64){++native_cancels;}
static std::function<void()>on_native_finish;
void aluminos_browser_v1_response_finish(u64 id,int error){if(on_native_finish)on_native_finish();assert(error==6);++native_finishes;for(auto view:views)view->m_network_requests.remove(id);}
using AluminosBrowserTask=std::function<void()>;
namespace AluminOSBrowser{template<class F>AluminosBrowserTask owned_task(F f){return f;}}
u32 aluminos_shell_schedule_retirement_v1(AluminosBrowserTask task){if(!accept_barrier){events.push_back("barrier-rejected");return 0;}owner_queue.push_back(move(task));return 1;}
static Vector<AluminosBrowserTask>delayed_wakes;
u64 aluminos_browser_v1_enqueue_after(u64,AluminosBrowserTask task){delayed_wakes.append(move(task));return delayed_wakes.size();}
namespace AK{struct MonotonicTime{static MonotonicTime now(){return {};}int64_t milliseconds(){return current_ms;}};}
#include "upstream.inc"
#include "browsing-context.inc"
#include "close.inc"
#include "embedding.inc"
static int tasks_for(Web::Page*page){int n=0;for(auto t:Web::HTML::loop.queue.tasks)if(t->m_document&&t->m_document->m_page==page)++n;return n;}
static std::vector<Web::DOM::Document*>documents;
// An explicit controlled live group's edges model a live opener's ownership.
// The engine's static Ref registries are not incorrectly promoted to GC roots.
static Vector<GC::Ptr<Web::HTML::BrowsingContextGroup>>controlled_group_roots;
void Cell::Visitor::visit(GC::Ptr<Web::Page>p){if(p&&seen.insert(p.ptr()).second)p->visit_edges(*this);}
void Cell::Visitor::visit(GC::Ptr<Web::HTML::BrowsingContext>p){if(p&&seen.insert(p.ptr()).second)p->visit_edges(*this);}
void Cell::Visitor::visit(GC::Ptr<Web::HTML::BrowsingContextGroup>p){if(p&&seen.insert(p.ptr()).second)p->visit_edges(*this);}
void Cell::Visitor::visit(GC::Ptr<Web::HTML::TraversableNavigable>p){if(p)navigables.insert(p.ptr());}
void Heap::collect_garbage(){++collections;if(!enabled)return;Cell::Visitor roots;roots.visit(controlled_group_roots);for(auto v:retired_views){auto nav=v->m_retiring_navigable.p;if(!nav)continue;auto page=static_cast<Web::HTML::TraversableNavigable*>(nav)->owner;bool timers=false;for(auto d:documents)if(d->m_page==page&&!d->window.m_timers.empty())timers=true;if(static_cast<Web::HTML::TraversableNavigable*>(nav)->destroyed&&!tasks_for(page)&&!timers&&!active_callback_holds&&!roots.navigables.contains(nav))nav->alive=false;}}
static void drain_html(){for(int turns=0;turns<100;++turns){auto&tasks=Web::HTML::loop.queue.tasks;auto it=std::find_if(tasks.begin(),tasks.end(),[](auto t){return t->is_runnable();});if(it==tasks.end())return;auto task=*it;tasks.erase(it);task->m_steps->function()();}assert(false&&"unbounded fixture task drain");}
static void collect(){current_ms+=250;aluminos_shell_v1_collect_retired_at_boundary();}
static void drain_owner(){while(!owner_queue.empty()){auto f=move(owner_queue.front());owner_queue.pop_front();f();}}
struct Scenario {
 Web::Page page;Web::HTML::BrowsingContextGroup group;ShellView view;Interaction interaction;Web::HTML::BrowsingContext topctx,childctx;Web::HTML::TraversableNavigable top;Web::HTML::Navigable child;Web::HTML::HistoryEntry topentry,childentry;Web::DOM::Document parent,descendant;Web::HTML::NavigableContainer container;Web::Fetch::Infrastructure::FetchController controller;
 Scenario(bool nested,u64 identity=1,Web::HTML::BrowsingContextGroup*shared=nullptr):group(page){
  view.m_id=identity;
  page.pc=&view;page.m_client=&view;page.m_top_level_traversable=&top;view.m_page=&page;view.m_interaction=&interaction;view.m_network_requests.set(437+(identity-1)*1000);views.append(&view);
  topctx.m_page=&page;(shared?shared:&group)->append(topctx);childctx.m_page=&page;
  top.owner=&page;top.top=&top;top.m_active_session_history_entry=&topentry;topentry.state.doc=&parent;top.m_session_history_entries.append(&topentry);
  parent.m_page=&page;parent.m_browsing_context=&topctx;parent.nav=&top;documents.push_back(&parent);Web::HTML::navigables.append(&top);
  Web::HTML::settings[&parent].records.append({&controller});
  if(nested){(shared?shared:&group)->append(childctx);child.top=&top;child.container=&parent;child.m_active_session_history_entry=&childentry;childentry.state.doc=&descendant;descendant.m_page=&page;descendant.m_browsing_context=&childctx;descendant.nav=&child;parent.children.append(&child);documents.push_back(&descendant);Web::HTML::navigables.append(&child);container.owner=&parent;container.content=&child;Web::HTML::NavigableContainer::all_instances().append(&container);
   descendant.window.m_timers.append({new Timer});Web::HTML::queue_global_task(Web::HTML::Task::Source::TimerTask,descendant.window,GC::create_function(heap_instance,[]{events.push_back("child-task-ran");}));}
 }
};
int main(int argc,char**argv){assert(argc==2);std::string mode=argv[1];bool context=mode.starts_with("context");bool nested=mode=="navigation"||mode=="descendant"||mode=="descendant-order"||mode.starts_with("context-nested");std::optional<Scenario>keeper;if(context){keeper.emplace(true,2);controlled_group_roots.append(&keeper->group);}Scenario s(nested,1,keeper?&keeper->group:nullptr);std::optional<Scenario>foreign;if(mode=="foreign")foreign.emplace(true,2);
 if(mode=="no-document"){s.topctx.remove();s.topentry.state.doc=nullptr;s.parent.m_browsing_context=nullptr;}
 if(mode=="inactive"){Web::HTML::all_navigables().remove(s.top);s.parent.nav=nullptr;}
 if((mode=="context-reentry"||mode=="context-nested-reentry"))on_traversable_closed=[&]{assert(s.parent.has_been_destroyed());s.view.close();if(s.topctx.group())s.topctx.remove();if(nested&&s.childctx.group())s.childctx.remove();};
 bool navigation_raced=false;
 if(mode=="navigation")on_native_finish=[&]{
  // A cancelled transport can immediately run a navigation continuation.
  // It must see every owned identity cancelled before document teardown.
  navigation_raced=s.top.ongoing_navigation||s.child.ongoing_navigation;
 };
 assert(aluminos_shell_v1_close(1)==0);
 if(mode=="navigation"&&navigation_raced)return 45;
assert(!s.view.m_open&&!s.view.m_page);assert(native_cancels==1&&native_finishes==1);assert(s.controller.m_state==((mode=="no-document"||mode=="inactive")?Web::Fetch::Infrastructure::FetchController::State::Running:Web::Fetch::Infrastructure::FetchController::State::Stopped));
 if(mode=="descendant-order"){
  // Destroying the top-level first makes the async child destruction task unrunnable.
  s.top.destroy_top_level_traversable();drain_html();collect();assert(!stopped_views.contains(1));return !s.descendant.has_been_destroyed()?0:2;
 }
 if(mode=="async-boundary"){collect();assert(!s.top.destroyed&&!s.view.rendering_retired()&&owner_queue.empty());}
 if((mode=="context-double"||mode=="context-nested-double"))s.view.close();
 if((mode=="context-external-remove"||mode=="context-nested-external-remove")&&s.topctx.group()){s.topctx.remove();if(nested)s.childctx.remove();}
 drain_html();
 if(context){
  if(s.topctx.group()||!s.topctx.removals){collect();assert(s.top.destroyed&&!s.view.rendering_retired()&&owner_queue.empty());std::cerr<<"BROWSING CONTEXT RETAINED: group-member="<<keeper->group.browsing_context_set().contains(s.topctx)<<" removals="<<s.topctx.removals<<" native-finish="<<native_finishes<<" callbacks="<<active_callback_holds<<" tasks="<<tasks_for(&s.page)<<" collections="<<heap_instance.collections<<" barrier="<<retirement_barriers.contains(1)<<"\n";return 43;}
  if(nested&&s.childctx.group()){collect();assert(s.top.destroyed&&s.parent.has_been_destroyed()&&s.descendant.has_been_destroyed()&&!s.parent.browsing_context()&&!s.descendant.browsing_context()&&!s.top.active_document()&&!s.child.active_document()&&s.descendant.window.m_timers.empty()&&!tasks_for(&s.page)&&!s.view.rendering_retired()&&owner_queue.empty());std::cerr<<"CHILD CONTEXT RETAINED: top-removals="<<s.topctx.removals<<" child-member="<<keeper->group.browsing_context_set().contains(s.childctx)<<" child-removals="<<s.childctx.removals<<" native-finish="<<native_finishes<<" callbacks="<<active_callback_holds<<" tasks="<<tasks_for(&s.page)<<" collections="<<heap_instance.collections<<" barrier="<<retirement_barriers.contains(1)<<"\n";return 44;}
  assert(s.topctx.removals==1&&!keeper->group.browsing_context_set().contains(s.topctx));assert(keeper->group.browsing_context_set().contains(keeper->topctx)&&keeper->topctx.removals==0&&keeper->view.m_open);assert(keeper->group.browsing_context_set().contains(keeper->childctx)&&keeper->childctx.removals==0&&!keeper->descendant.has_been_destroyed()&&keeper->descendant.window.m_timers.size()==1);
  assert(!keeper->parent.has_been_destroyed()&&keeper->controller.m_state==Web::Fetch::Infrastructure::FetchController::State::Running&&keeper->view.m_network_requests.size()==1);
  if(mode!="context-external-remove"&&mode!="context-nested-external-remove"){auto last_document=std::find(events.rbegin(),events.rend(),"document-cleared");assert(last_document!=events.rend()&&last_document.base()<=std::find(events.begin(),events.end(),"context-removed"));}
  if(nested)assert(s.descendant.has_been_destroyed()&&s.descendant.window.m_timers.empty()&&s.childctx.removals==1&&!s.childctx.group()&&!keeper->group.browsing_context_set().contains(s.childctx));
  s.view.close();assert(s.topctx.removals==1&&native_cancels==1&&native_finishes==1);
 }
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
 if(foreign){assert(foreign->top.ongoing_navigation&&foreign->child.ongoing_navigation);assert(foreign->view.m_open&&foreign->view.m_page&&!foreign->descendant.has_been_destroyed()&&foreign->descendant.window.m_timers.size()==1&&foreign->view.m_network_requests.size()==1);}
 std::cout<<"PASS "<<mode<<" native-cancel="<<native_cancels<<" native-finish="<<native_finishes<<" collections="<<heap_instance.collections<<"\n";
}

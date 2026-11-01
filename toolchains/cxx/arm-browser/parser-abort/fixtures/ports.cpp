// Typed DOM/tokenizer ports. Production parser/Document methods and native
// spin/dispatch bodies are inserted by test_abort.py without rewriting them.
#include <cassert>
#include <functional>
#include <memory>
#include <optional>
#include <string>
#include <vector>
#include <cstdio>
#include <cstdlib>
#define VERIFY(x) assert(x)
#define VERIFY_NOT_REACHED() abort()
extern "C" {
struct BrowserTask {void* capture; void(*run)(void*); void(*destroy)(void*);};
void parser_fixture_init(); void aluminos_browser_v1_assert_owner_thread();
void aluminos_browser_v1_enqueue(BrowserTask); void aluminos_browser_v1_dispatch_one();
unsigned aluminos_browser_v1_quit_requested();
}
namespace GC {
template<class T> using Ref=T*;
template<class T> using Ptr=T*;
template<class T> using Root=std::shared_ptr<T>;
template<class T> struct Function {std::function<T> f; auto& function(){return f;}};
template<class F> auto create_function(int,F f) {using R=decltype(f()); return std::make_shared<Function<R()>>(Function<R()>{f});}
}
namespace Core {struct EventLoop {static EventLoop& current(){static EventLoop e;return e;}bool was_exit_requested(){return false;}};}
namespace AluminOSBrowser {struct EventLoop {void spin_until(GC::Root<GC::Function<bool()>>);};}
struct Loop:AluminOSBrowser::EventLoop{};
Loop& main_thread_event_loop(){static Loop l;return l;}
void enqueue(std::function<void()> f){auto*p=new std::function<void()>(f);aluminos_browser_v1_enqueue({p,[](void*p){(*static_cast<std::function<void()>*>(p))();},[](void*p){delete static_cast<std::function<void()>*>(p);}});}
char const*operator""_string(char const*s,size_t){return s;}
namespace Web {
namespace HTML {struct HTMLParser;enum class DocumentReadyState{Interactive,Complete};namespace EventNames{constexpr auto DOMContentLoaded="DOMContentLoaded",load="load",pageshow="pageshow";}struct Task{enum class Source{DOMManipulation};};}
namespace DOM {struct Element{};struct Event{bool bubbles=false;static auto create(int,char const*){return std::make_shared<Event>();}void set_bubbles(bool b){bubbles=b;}};
struct Script {bool ready=false;unsigned executed=0;std::function<void()> on_execute;bool is_ready_to_be_parser_executed(){return ready;}void execute_script(){++executed;if(on_execute)on_execute();}};
struct Scripts:std::vector<Script*> {bool is_empty(){return empty();}Script*first(){return front();}Script*take_first(){auto*p=front();erase(begin());return p;}};
struct Timing {int dom_content_loaded_event_start_time=0,dom_content_loaded_event_end_time=0,load_event_start_time=0,load_event_end_time=0;};
struct Indicated {template<class T>bool has(){return false;}template<class T>T get(){return nullptr;}};
struct Document {HTML::HTMLParser*parser{};std::optional<int>m_navigation_id=1;bool m_active_parser_was_aborted=false,destroyed=false,blocked=false,delay=false,context=true,shown=false,post=false,salvageable=true;unsigned events=0,finished=0,detach=0;Scripts deferred,asap;Timing timing;int& heap(){static int h=0;return h;}int realm(){return 0;}bool has_been_destroyed(){return destroyed;}HTML::HTMLParser*active_parser(){return parser;}void abort();void make_unsalvageable(char const*){salvageable=false;}void update_readiness(HTML::DocumentReadyState){}bool browsing_context(){return context;}bool has_a_style_sheet_that_is_blocking_scripts(){return blocked;}auto&scripts_to_execute_when_parsing_has_finished(){return deferred;}auto&scripts_to_execute_as_soon_as_possible(){return asap;}bool anything_is_delaying_the_load_event(){return delay;}Indicated determine_the_indicated_part(){return{};}void scroll_to_the_fragment(){}Timing&load_timing_info(){return timing;}void dispatch_event(std::shared_ptr<Event>){++events;}void detach_parser(std::nullptr_t){++detach;parser=nullptr;}bool page_showing(){return shown;}void set_page_showing(bool b){shown=b;}void completely_finish_loading(){++finished;}void set_ready_for_post_load_tasks(bool b){post=b;}};
}
namespace HTML {using DOM::Document;using DOM::Script;
struct Tokenizer {bool blocked=false,aborted=false;unsigned unblocks=0,updates=0;void set_blocked(bool b){blocked=b;if(!b)++unblocks;}void abort(){aborted=true;}void update_insertion_point(){++updates;}void undefine_insertion_point(){}};
struct Stack:std::vector<int>{bool is_empty(){return empty();}int pop(){auto v=back();pop_back();return v;}};
struct HTMLParser {Document*m_document;bool m_aborted=false,m_parsing_fragment=false,m_parser_pause_flag=false;Tokenizer m_tokenizer;Stack m_stack_of_open_elements;unsigned nesting=0;bool aborted(){return m_aborted;}int& heap(){static int h=0;return h;}Document&document(){return *m_document;}void abort();void blocking(Script*the_script);static void the_end(GC::Ref<Document>,GC::Ptr<HTMLParser>);unsigned script_nesting_level(){return nesting;}void increment_script_nesting_level(){++nesting;}void decrement_script_nesting_level(){--nesting;}};
struct Window {Document*d;void dispatch_event(std::shared_ptr<DOM::Event>){++d->events;}void fire_a_page_transition_event(char const*,bool){++d->events;}};
Window&relevant_global_object(Document&d){static Window w;w.d=&d;return w;}
template<class T>T&as(T&v){return v;}
template<class F>void queue_global_task(Task::Source,Document&,std::shared_ptr<GC::Function<F>> f){enqueue([f]{f->function()();});}
}
namespace HighResolutionTime {template<class T>int current_high_resolution_time(T&){return 0;}}
}

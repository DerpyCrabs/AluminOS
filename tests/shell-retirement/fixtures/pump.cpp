// Inert host seams around actual entry-pump and retirement-boundary functions.
// This models a producer requiring a later collection, not LibGC or a Google root.
#include <cassert>
#include <cstdint>
#include <utility>
#include <cstdio>
#include <cstring>
#include <aluminos/browser-v1.h>
using std::move;
namespace AluminOSBrowser {
#include "owned-task.inc"
}
#include "entry.h"
extern "C" void aluminos_browser_v1_assert_owner_thread();
extern "C" void aluminos_browser_v1_dispatch_one();
extern "C" uint32_t aluminos_browser_v1_quit_requested();
extern "C" uint64_t fixture_now_ms();
extern "C" void fixture_outside_callback_and_mask();
struct View { int interaction_sync(){fixture_outside_callback_and_mask();return 0;} };
static View inert_view;static View*view=&inert_view;
static uint32_t last_status=ALUMINOS_BROWSER_ENTRY_OK;
static bool collection_requested=false;static bool retirement_wake_pending=false;static int64_t next_collection_ms=0;
static unsigned collections=0,shell_ticks=0,needed_collections=2,barriers=0;static bool retired=false;
struct Retired {bool is_empty()const{return retired;}unsigned size()const{return retired?0:1;}};static Retired retired_views;
struct Barriers {unsigned size()const{return barriers;}};static Barriers retirement_barriers;
namespace AK {struct MonotonicTime {static MonotonicTime now(){return {};}int64_t milliseconds(){return fixture_now_ms();}};}
struct Heap {void collect_garbage(){fixture_outside_callback_and_mask();++collections;}};
struct VM {Heap&heap(){static Heap h;return h;}};
namespace Web::Bindings {VM&main_thread_vm(){static VM vm;return vm;}}
#include "retirement-diagnostic.inc"
extern "C" void aluminos_libc_v1_LibcLog(char const* text){std::fputs(text,stdout);}
static unsigned graph_probes=0;
static void retirement_root_path(){fixture_outside_callback_and_mask();assert(collections==2);assert(++graph_probes==1);}
static void schedule_retirement_barriers(){fixture_outside_callback_and_mask();if(collections>=needed_collections)retired=true;}
extern "C" void aluminos_shell_v1_tick(uint64_t){fixture_outside_callback_and_mask();++shell_ticks;}
#include "entry-pump.inc"
extern "C" uint64_t fixture_enqueue_after(uint64_t,AluminosBrowserTask);
#define aluminos_browser_v1_enqueue_after fixture_enqueue_after
#ifdef OLD_BOUNDARY
#include "old-retirement-boundary.inc"
#else
#include "retirement-boundary.inc"
#endif
#undef aluminos_browser_v1_enqueue_after
extern "C" void fixture_close_producer(){collection_requested=true;}
extern "C" unsigned fixture_collections(){return collections;}
extern "C" unsigned fixture_ticks(){return shell_ticks;}
extern "C" bool fixture_pending(){return !retired;}
extern "C" void fixture_configure(unsigned needed,bool empty,unsigned already_barriers){needed_collections=needed;retired=empty;barriers=already_barriers;}
extern "C" bool fixture_wake_pending(){return retirement_wake_pending;}

extern "C" void fixture_check_diagnostic_limit(){
    auto deadline=next_collection_ms;auto pending=retirement_wake_pending;auto requested=collection_requested;
    for(unsigned i=0;i<100;++i)retirement_phase(99);
    assert(retirement_diagnostic_records==64);
    assert(next_collection_ms==deadline&&retirement_wake_pending==pending&&collection_requested==requested);
    assert(graph_probes==1);
}

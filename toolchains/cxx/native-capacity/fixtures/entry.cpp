#include <cassert>
#include <cstdint>
#include <limits>
#include <iostream>
#include <vector>
#include <utility>
#include "entry.h"
using std::move;template<class T>using NumericLimits=std::numeric_limits<T>;
namespace Web {struct InputEvent{unsigned payload;};struct QueuedInputEvent{uint64_t id;InputEvent event;size_t coalesced;};namespace HTML {struct Loop {unsigned scheduled=0;void schedule(){++scheduled;}};static Loop loop;Loop& main_thread_event_loop(){return loop;}}}
struct Queue:std::vector<Web::QueuedInputEvent>{void enqueue(Web::QueuedInputEvent e){push_back(move(e));}};
struct View {Queue queue;unsigned synced=0;uint64_t id(){return 19;}Queue& input_event_queue(){return queue;}uint32_t interaction_sync(){++synced;return 0;}};
static View* view;static auto last_status=ALUMINOS_BROWSER_ENTRY_OK;static unsigned dispatched;static bool quit;
void aluminos_browser_v1_assert_owner_thread(){}void aluminos_browser_v1_dispatch_one(){++dispatched;}bool aluminos_browser_v1_quit_requested(){return quit;}
#include "actual-entry.inc"
int main(){assert(dimensions(8193,8194));assert(dimensions(INT32_MAX,INT32_MAX));assert(!dimensions(0,1));assert(!dimensions(uint32_t(INT32_MAX)+1,1));assert(enqueue({1})==ALUMINOS_BROWSER_ENTRY_STATE);View actual;view=&actual;for(unsigned i=0;i<4096;++i)assert(enqueue({i})==0);assert(actual.queue.size()==4096&&Web::HTML::loop.scheduled==4096);for(unsigned i=0;i<4096;++i){auto const& e=actual.queue[i];assert(e.id==19&&e.event.payload==i&&e.coalesced==0);}assert(aluminos_browser_entry_v1_pump(0)==0&&dispatched==0);assert(aluminos_browser_entry_v1_pump(128)==0&&dispatched==128&&actual.synced==128);quit=true;assert(aluminos_browser_entry_v1_pump(128)==ALUMINOS_BROWSER_ENTRY_STATE&&dispatched==129);std::cout<<"PASS actual Entry signed geometry + 4096 retained events + 128 requested dispatches + genuine quit\n";}

// Compile the actual embedding enqueue() against a small deterministic Page queue.
#include <cassert>
#include <cstdint>
#include <deque>
#include <iostream>
#include <limits>
#include <unordered_map>
#include <utility>
#include <variant>
using u32=uint32_t;
using u64=uint64_t;
using std::move;
template<typename T> using NumericLimits=std::numeric_limits<T>;
constexpr u32 ALUMINOS_INTERACTION_BUSY=7;
namespace Web {
struct MouseEvent {
    enum class Type {MouseDown,MouseUp,MouseMove,MouseLeave,MouseWheel,DoubleClick};
    Type type;
    int position=0;
    u32 buttons=0,modifiers=0;
};
struct KeyEvent {int key=0;};
struct InputEvent {
    std::variant<MouseEvent,KeyEvent> value;
    InputEvent(MouseEvent event):value(event){}
    InputEvent(KeyEvent event):value(event){}
    template<typename T> T* get_pointer(){return std::get_if<T>(&value);}
};
struct QueuedInputEvent {u64 page_id;InputEvent event;size_t coalesced_event_count;};
namespace HTML {
struct Loop {unsigned schedules=0;void schedule(){schedules++;}};
Loop loop;
Loop& main_thread_event_loop(){return loop;}
}
}
struct Queue {
    std::deque<Web::QueuedInputEvent> values;
    size_t size()const{return values.size();}
    bool is_empty()const{return values.empty();}
    Web::QueuedInputEvent& tail(){return values.back();}
    void enqueue(Web::QueuedInputEvent event){values.push_back(move(event));}
    Web::QueuedInputEvent dequeue(){auto result=move(values.front());values.pop_front();return result;}
};
struct View {Queue queue;Queue& input_event_queue(){return queue;}};
std::unordered_map<u64,View> views;
View* find(u64 id){auto it=views.find(id);return it==views.end()?nullptr:&it->second;}
#include "enqueue.inc"
using Type=Web::MouseEvent::Type;
Web::InputEvent mouse(int x,Type type=Type::MouseMove,u32 buttons=0,u32 modifiers=0){return Web::MouseEvent{type,x,buttons,modifiers};}
void reset(){views.clear();views.try_emplace(1);views.try_emplace(2);Web::HTML::loop.schedules=0;}
Web::MouseEvent& motion(Web::QueuedInputEvent& event){auto* result=event.event.get_pointer<Web::MouseEvent>();assert(result);return *result;}
int main(){
    reset();
    for(int i=0;i<10000;i++)assert(enqueue(1,mouse(i))==0);
    auto& queue=find(1)->queue;
    assert(queue.size()==1&&motion(queue.tail()).position==9999);
    assert(queue.tail().coalesced_event_count==9999);
    assert(Web::HTML::loop.schedules==1);
    auto active=queue.dequeue();
    for(int i=10000;i<20000;i++)assert(enqueue(1,mouse(i))==0);
    assert(motion(active).position==9999&&active.coalesced_event_count==9999);
    assert(queue.size()==1&&motion(queue.tail()).position==19999&&queue.tail().coalesced_event_count==9999);
    // The upstream completion loop reports one handled event plus every replaced event.
    assert(active.coalesced_event_count+1+queue.tail().coalesced_event_count+1==20000);

    for(auto type:{Type::MouseDown,Type::MouseUp,Type::MouseWheel,Type::MouseLeave,Type::DoubleClick}){
        reset();auto& repeated=find(1)->queue;
        assert(enqueue(1,mouse(1,type))==0&&enqueue(1,mouse(2,type))==0);
        assert(repeated.size()==2&&repeated.tail().coalesced_event_count==0);
        reset();auto& edges=find(1)->queue;
        assert(enqueue(1,mouse(1))==0);
        assert(enqueue(1,mouse(2,type))==0);assert(enqueue(1,mouse(3))==0);
        assert(edges.size()==3);
    }
    reset();auto& edges=find(1)->queue;
    assert(enqueue(1,mouse(0))==0);
    assert(enqueue(1,Web::KeyEvent{42})==0);auto count=edges.size();
    assert(enqueue(1,mouse(4))==0&&edges.size()==count+1);
    assert(enqueue(1,mouse(5,Type::MouseMove,1))==0);
    assert(enqueue(1,mouse(6,Type::MouseMove,1,2))==0);
    assert(edges.size()==count+3);
    assert(enqueue(1,mouse(7,Type::MouseMove,1,2))==0&&edges.size()==count+3);
    assert(edges.tail().coalesced_event_count==1);
    // A different Page identity in an unprocessed tail is a strict boundary.
    edges.tail().page_id=2;count=edges.size();
    assert(enqueue(1,mouse(8,Type::MouseMove,1,2))==0&&edges.size()==count+1);
    assert(enqueue(2,mouse(9))==0&&find(2)->queue.size()==1);
    assert(motion(edges.tail()).position==8);

    reset();auto& full=find(1)->queue;
    for(int i=0;i<255;i++)assert(enqueue(1,Web::KeyEvent{i})==0);
    assert(enqueue(1,mouse(100))==0&&full.size()==256);
    assert(enqueue(1,mouse(101))==0&&full.size()==256);
    assert(motion(full.tail()).position==101&&full.tail().coalesced_event_count==1);
    auto schedules=Web::HTML::loop.schedules;
    assert(enqueue(1,mouse(102,Type::MouseDown,1))==ALUMINOS_INTERACTION_BUSY);
    assert(enqueue(1,mouse(102,Type::MouseWheel))==ALUMINOS_INTERACTION_BUSY);
    assert(enqueue(1,Web::KeyEvent{999})==ALUMINOS_INTERACTION_BUSY);
    assert(enqueue(1,mouse(103,Type::MouseMove,1))==ALUMINOS_INTERACTION_BUSY);
    assert(enqueue(1,mouse(104,Type::MouseMove,0,2))==ALUMINOS_INTERACTION_BUSY);
    assert(full.size()==256&&motion(full.tail()).position==101&&full.tail().coalesced_event_count==1);
    assert(Web::HTML::loop.schedules==schedules);
    full.tail().coalesced_event_count=NumericLimits<size_t>::max()-1;
    assert(enqueue(1,mouse(105))==0);
    assert(full.tail().coalesced_event_count==NumericLimits<size_t>::max());
    assert(enqueue(1,mouse(106))==ALUMINOS_INTERACTION_BUSY);
    assert(full.tail().coalesced_event_count==NumericLimits<size_t>::max()&&motion(full.tail()).position==105);
    assert(Web::HTML::loop.schedules==schedules);
    assert(enqueue(999,mouse(106))==2);
    std::cout<<"PASS actual embedding enqueue: burst/counts/boundaries/capacity/overflow/active stability\n";
}

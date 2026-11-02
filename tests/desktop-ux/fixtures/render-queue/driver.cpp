#include <cassert>
#include <vector>
struct Document { bool svg=false; bool is_decoded_svg(){return svg;} };
struct Navigable {
    bool traversable=true, opportunity=true, closed=false;
    Document* document;
    bool is_traversable(){return traversable;}
    bool has_a_rendering_opportunity(){return opportunity;}
    Document* active_document(){return document;}
    Navigable* active_window(){return this;}
};
struct Task {enum class Source {Rendering};};
struct Queue {
    std::vector<Navigable*> owners;
    bool has_rendering_tasks(){return !owners.empty();}
};
namespace HighResolutionTime {int unsafe_shared_current_time(){return 1;}}
struct EventLoop {
    Queue queue; Queue* m_task_queue=&queue;
    int m_last_render_opportunity_time=0, function=0;int* m_rendering_task_function=&function;
    std::vector<Navigable*> navigables;
    auto& all_navigables(){return navigables;}
    void queue_global_task(Task::Source,Navigable& owner,int){queue.owners.push_back(&owner);}
    void queue_a_task(Task::Source,EventLoop* loop,Document* owner,int){assert(loop==this&&!owner);queue.owners.push_back(nullptr);}
    void queue_task_to_update_the_rendering();
};
#include "queue.inc"
int main(){
    Document doc,svg{true};
    Navigable a{true,true,false,&doc},b=a,c=a,d=a;
    EventLoop loop;loop.navigables={&a,&b,&c,&d};
    loop.queue_task_to_update_the_rendering();assert(loop.queue.owners.size()==1);
    loop.queue_task_to_update_the_rendering();assert(loop.queue.owners.size()==1);
    a.closed=true;
    int executed=0;for(auto* owner:loop.queue.owners)if(!owner||!owner->closed)++executed;
    assert(executed==1); // First window closes before the task executes.
    loop.queue.owners.clear();a.traversable=false;b.opportunity=false;c.document=nullptr;d.document=&svg;
    loop.queue_task_to_update_the_rendering();assert(loop.queue.owners.empty());
    b.opportunity=true;loop.queue_task_to_update_the_rendering();assert(loop.queue.owners.size()==1);
}

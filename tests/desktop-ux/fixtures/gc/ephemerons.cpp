#include <cassert>
#include <functional>
#include <optional>
#include <unordered_map>
#include <vector>
#define VERIFY(x) assert(x)
template<class T> struct Vector : std::vector<T> { void append(T value){this->push_back(value);} };
template<class K,class V> struct HashMap {
    std::unordered_map<K,V> data;
    V& ensure(K key){return data[key];}
    std::optional<V> take(K key){auto it=data.find(key);if(it==data.end())return {};auto result=std::move(it->second);data.erase(it);return result;}
};
namespace GC {
struct Cell {
    bool marked=false;
    bool is_marked()const{return marked;}
    struct Visitor {
        virtual ~Visitor()=default;
        virtual void visit(Cell&)=0;
        void visit(Cell* cell){if(cell)visit(*cell);}
    };
    std::function<void(Visitor&)> edges;
};
}
#include "production-ephemerons.inc"
struct Marker:GC::Cell::Visitor {
    using Visitor::visit;
    std::vector<GC::Cell*> queue;
    unsigned visited=0;
    void visit(GC::Cell& cell)override {if(!cell.marked){cell.marked=true;queue.push_back(&cell);}}
    void drain(){while(!queue.empty()){auto* cell=queue.back();queue.pop_back();++visited;GC::mark_ephemeron_values(*this,*cell);if(cell->edges)cell->edges(*this);}}
};
int main(){
    Marker marker;
    GC::EphemeronEdges edges{marker,{}};
    GC::s_ephemeron_edges=&edges;
    GC::Cell dead_key,dead_value,live_key,live_value;
    dead_value.edges=[&](auto& visitor){visitor.visit(dead_key);};
    GC::visit_ephemeron(marker,dead_key,dead_value);
    GC::visit_ephemeron(marker,live_key,live_value);
    marker.visit(live_key);marker.drain();
    assert(live_key.marked&&live_value.marked&&!dead_key.marked&&!dead_value.marked);
    // Values may expose other keys or other WeakMaps after their initial scan.
    std::vector<GC::Cell> chain(50000);
    for(size_t i=chain.size()-1;i>0;--i)GC::visit_ephemeron(marker,chain[i-1],chain[i]);
    marker.visit(chain[0]);marker.drain();
    for(auto& cell:chain)assert(cell.marked);
    assert(marker.visited==chain.size()+2);
    GC::Cell late_value;
    GC::visit_ephemeron(marker,live_key,late_value);marker.drain();assert(late_value.marked);
    GC::Cell a,b;
    GC::visit_ephemeron(marker,a,b);GC::visit_ephemeron(marker,b,a);marker.drain();
    assert(!a.marked&&!b.marked);
    GC::s_ephemeron_edges=nullptr;
    // Non-marking graph inspection still observes the edge.
    struct Inspector:GC::Cell::Visitor{unsigned count=0;void visit(GC::Cell&)override{++count;}} inspector;
    GC::visit_ephemeron(inspector,dead_key,dead_value);assert(inspector.count==1);
}

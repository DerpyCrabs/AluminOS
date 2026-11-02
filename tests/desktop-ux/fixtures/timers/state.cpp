#include <cassert>
#include <cstdint>
#include <set>
#include <string>
#include <variant>
#include <vector>
using i32=int;
using std::move;
using String=std::string;
template<class T>using Vector=std::vector<T>;
template<class T>struct Optional {uintptr_t payload=0;bool present=false;};
namespace GC {
struct Cell;
struct Visitor {
    std::set<Cell const*> seen;
    template<class T>void visit(T* p){if(p)seen.insert(p);}
    template<class T>void visit(std::vector<T> const& values){for(auto value:values)visit(value);}
};
struct Cell {using Visitor=GC::Visitor;virtual ~Cell()=default;void trace(Visitor& v){visit_edges(v);}protected:virtual void visit_edges(Visitor&) {}};
template<class T>using Ref=T*;
template<class T>using Ptr=T*;
template<class T>struct RootVector:Vector<T>{using Vector<T>::Vector;};
}
#define GC_CELL(Type, Parent) using Base=Parent
#define GC_DECLARE_ALLOCATOR(Type)
#define GC_DEFINE_ALLOCATOR(Type)
namespace JS {using Value=GC::Cell*;}
namespace WebIDL {struct CallbackType:GC::Cell {};}
struct Script:GC::Cell {};
template<class... T>struct Overloads:T...{using T::operator()...;};
struct TimerHandler {
    std::variant<GC::Ref<WebIDL::CallbackType>,String> value;
    template<class A,class B>void visit(A a,B b) const{std::visit(Overloads<A,B>{a,b},value);}
};
#include "state.inc"
int main(){
    WebIDL::CallbackType callback; Script script; GC::Cell arg,unrelated;
    GC::RootVector<JS::Value> arguments{&arg};
    // Deliberately put a heap-looking word in inactive scalar storage.
    Optional<i32> inactive{reinterpret_cast<uintptr_t>(&unrelated),false};
    TimerTaskState state(TimerHandler{&callback},20,arguments,true,7,&script,inactive);
    assert(arguments.empty());
    GC::Visitor visitor;state.trace(visitor);
    assert((visitor.seen==std::set<GC::Cell const*>{&callback,&script,&arg}));
    GC::RootVector<JS::Value> empty;
    TimerTaskState text(TimerHandler{String("1+1")},0,empty,false,8,nullptr,inactive);
    GC::Visitor text_visitor;text.trace(text_visitor);assert(text_visitor.seen.empty());
}

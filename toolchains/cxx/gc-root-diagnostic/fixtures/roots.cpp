#include <cassert>
#include <cstdint>
#include <functional>
#include <map>
#include <set>
#include <vector>
using FlatPtr = uintptr_t;
template<class K, class V> struct HashMap : std::map<K, V> {
    void set(K k, V v) { (*this)[k] = v; }
    auto keys() const { std::vector<K> v; for (auto const& row : *this) v.push_back(row.first); return v; }
};
template<class T> struct HashTable : std::set<T> { void set(T v) { this->insert(v); } };
struct Cell { enum class State { Live }; bool must_survive_garbage_collection() { return false; } };
struct alignas(16384) HeapBlock {
    static HeapBlock* from_cell(Cell const* cell) { return reinterpret_cast<HeapBlock*>(reinterpret_cast<FlatPtr>(cell) & ~FlatPtr(16383)); }
    bool overrides_must_survive_garbage_collection() { return false; }
    template<Cell::State, class F> void for_each_cell_in_state(F) { }
};
struct HeapRoot {
    enum class Type { ConservativeVector, HeapFunctionCapturedPointer, MustSurviveGC, RegisterPointer, Root, RootHashMap, RootVector, StackPointer, VM };
    Type type;
    void const* location = nullptr;
};
enum class IterationDecision { Continue };
#ifdef CONTEXT_BRIDGE
extern "C" bool aluminos_gc_root_is_outside(uintptr_t);
template<class T> struct TemporaryChange {
    T& variable; T old;
    TemporaryChange(T& variable, T value) : variable(variable), old(variable) { variable = value; }
    ~TemporaryChange() { variable = old; }
};
#endif
constexpr bool HEAP_DEBUG = false;
template<class... T> void dbgln(char const*, T const&...) { }
struct Event { unsigned stage = 0, kind = 0; FlatPtr cell = 0, location = 0; };
std::vector<Event> events;
namespace AluminosRetention12 {
struct Log {
    Event event;
    explicit Log(char const*) { }
    void field(char const* key, uint64_t value) {
        if (key[0] == 's') event.stage = value;
        else if (key[0] == 'k') event.kind = value;
        else if (key[0] == 'c') event.cell = value;
        else event.location = value;
    }
    void emit() { events.push_back(event); }
};
}
struct Root {
    Cell* pointer;
    Cell* cell() const { return pointer; }
    int const& source_location() const { static int location = 0; return location; }
};
struct RootCollection {
    Cell* pointer;
    void gather_roots(HashMap<Cell*, HeapRoot>& roots) { roots.set(pointer, HeapRoot { HeapRoot::Type::RootVector }); }
};
struct Heap {
    HeapBlock block;
    Cell* valid() { return reinterpret_cast<Cell*>(reinterpret_cast<FlatPtr>(&block) + 128); }
    static Cell* invalid() { return reinterpret_cast<Cell*>(FlatPtr(0x0000ffff804433a0)); }
    static Cell* other_invalid() { return reinterpret_cast<Cell*>(FlatPtr(0x0000ffff804433b0)); }
    std::vector<Root> m_roots {{nullptr}};
    std::vector<RootCollection> m_root_vectors {{other_invalid()}};
    std::vector<RootCollection> m_root_hash_maps;
    template<class F> void for_each_block(F f) { f(block); }
    void m_gather_embedder_roots(HashMap<Cell*, HeapRoot>& roots) {
#ifdef CONTEXT_BRIDGE
        assert(aluminos_gc_root_is_outside(reinterpret_cast<FlatPtr>(invalid())));
        assert(!aluminos_gc_root_is_outside(reinterpret_cast<FlatPtr>(valid())));
#endif
        roots.set(valid(), HeapRoot { HeapRoot::Type::VM });
        roots.set(invalid(), HeapRoot { HeapRoot::Type::VM });
    }
    void gather_conservative_roots(HashMap<Cell*, HeapRoot>& roots, HashTable<HeapBlock*> const&) {
        roots.set(valid(), HeapRoot { HeapRoot::Type::StackPointer });
    }
    void gather_roots(HashMap<Cell*, HeapRoot>&, HashTable<HeapBlock*>&);
};
#include "gather.inc"
int main() {
    Heap heap;
    HashMap<Cell*, HeapRoot> roots;
    HashTable<HeapBlock*> blocks;
#ifdef CONTEXT_BRIDGE
    assert(!aluminos_gc_root_is_outside(reinterpret_cast<FlatPtr>(Heap::invalid())));
#endif
    heap.gather_roots(roots, blocks);
#ifdef CONTEXT_BRIDGE
    assert(!aluminos_gc_root_is_outside(reinterpret_cast<FlatPtr>(Heap::invalid())));
#endif
    assert(blocks.contains(&heap.block));
    assert(roots.size() == 4 && roots.contains(heap.valid()) && roots.contains(nullptr));
    assert(roots.contains(Heap::invalid()) && roots.contains(Heap::other_invalid()));
    assert(events.size() == 7);
    unsigned counts[6] {};
    for (auto const& event : events) {
        assert(event.stage >= 1 && event.stage <= 5);
        ++counts[event.stage];
        assert(event.cell == reinterpret_cast<FlatPtr>(Heap::invalid()) || event.cell == reinterpret_cast<FlatPtr>(Heap::other_invalid()));
        if (event.cell == reinterpret_cast<FlatPtr>(Heap::invalid())) assert(event.kind == 8);
        else { assert(event.stage >= 4); assert(event.kind == 6); }
    }
    assert(counts[1] == 1 && counts[2] == 1 && counts[3] == 1 && counts[4] == 2 && counts[5] == 2);
}

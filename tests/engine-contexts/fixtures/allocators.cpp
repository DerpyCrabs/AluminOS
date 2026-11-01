#include <atomic>
#include <barrier>
#include <cassert>
#include <cstddef>
#include <list>
#include <memory>
#include <mutex>
#include <thread>
#include <vector>
#define VERIFY(x) assert(x)
template<class T> using NonnullOwnPtr=std::unique_ptr<T>;
template<class T,class... A> auto make(A&&... args) {return std::make_unique<T>(std::forward<A>(args)...);}
template<class K,class V> class HashMap {
    struct Entry { K key; V value; };
    std::list<Entry> entries;
public:
    template<class F> V& ensure(K key,F create) {
        for (auto& e:entries) if (e.key==key) return e.value;
        entries.push_back({key,create()});return entries.back().value;
    }
    auto begin() {return entries.begin();} auto end() {return entries.end();}
};
namespace GC {
struct Heap { unsigned identity; };
struct Cell { unsigned owner; };
struct Node {
    bool linked=false;
    bool is_in_list() const {return linked;}
    void remove() {assert(linked);linked=false;}
};
struct CellAllocator {
    static inline std::atomic<int> live=0;
    size_t m_cell_size;
    char const* m_class_name;
    bool m_overrides_must_survive_garbage_collection,m_overrides_finalize;
    Node m_list_node;
    std::mutex mutex;
    unsigned block_owner=0;
    std::vector<std::unique_ptr<Cell>> cells;
    CellAllocator(size_t size,char const* name,bool survive,bool finalize)
        :m_cell_size(size),m_class_name(name),m_overrides_must_survive_garbage_collection(survive),m_overrides_finalize(finalize) {++live;}
    ~CellAllocator() {assert(!m_list_node.linked);--live;}
    Cell* allocate_cell(Heap&);
    Cell* allocate_owned_cell(Heap& heap) {
        std::lock_guard guard(mutex);
        if (!block_owner) block_owner=heap.identity;
        assert(block_owner==heap.identity);
        m_list_node.linked=true;
        cells.push_back(std::make_unique<Cell>(Cell{heap.identity}));
        return cells.back().get();
    }
};
PRODUCTION_CONTEXT
}
int main() {
    GC::CellAllocator type_a(64,"A",true,false),type_b(128,"B",false,true);
    constexpr unsigned count=8;
    std::barrier ready(count),finish(count);
    std::vector<std::thread> threads;
    for (unsigned index=0;index<count;++index) threads.emplace_back([&,index] {
        for (unsigned cycle=0;cycle<50;++cycle) {
            GC::Heap heap{1+index+cycle*count};
            GC::create_heap_allocators(heap);
            ready.arrive_and_wait(); // Every context is alive concurrently.
            for (unsigned n=0;n<512;++n) {
                auto* cell=(n%2?type_a:type_b).allocate_cell(heap);
                assert(cell->owner==heap.identity);
            }
            finish.arrive_and_wait();
            GC::destroy_heap_allocators(heap);
        }
    });
    for (auto& thread:threads) thread.join();
    assert(GC::CellAllocator::live==2); // Only immutable descriptors remain.
    assert(!type_a.m_list_node.linked && !type_b.m_list_node.linked);
}

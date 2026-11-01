#pragma once
namespace GC {
class Heap;
// One execution context owns its heap and all mutable allocation lists. Static
// type allocators describe cell shape only; they never contain live blocks.
void create_heap_allocators(Heap&);
void destroy_heap_allocators(Heap&);
}

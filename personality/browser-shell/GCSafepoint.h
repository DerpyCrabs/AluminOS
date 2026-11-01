#pragma once

namespace GC { class Heap; }

namespace AluminOSShell {
// Only after returning from every engine callback: persistent references must
// be registered GC roots. Ordinary in-engine collections still scan the stack.
void collect_at_safepoint(GC::Heap&);
}

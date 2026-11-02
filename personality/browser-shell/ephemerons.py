"""Trace WeakMap values conditionally, without changing the pinned Visitor ABI."""
from pathlib import Path
import json
import subprocess
from compile_inputs import authenticate, load, sha

WEAK_MAP = 'a03caf113e91151e1a6a681c6bb2897023a51f75284b3eaf81310b979783f5b3'
CONTEXT = '''
namespace GC {
struct EphemeronEdges {
    Cell::Visitor& visitor;
    HashMap<Cell*, Vector<Cell*>> waiting;
};
static thread_local EphemeronEdges* s_ephemeron_edges;
void visit_ephemeron(Cell::Visitor& visitor, Cell& key, Cell& value)
{
    if (!s_ephemeron_edges || &s_ephemeron_edges->visitor != &visitor || key.is_marked()) {
        visitor.visit(value);
        return;
    }
    s_ephemeron_edges->waiting.ensure(&key).append(&value);
}
static void mark_ephemeron_values(Cell::Visitor& visitor, Cell& key)
{
    VERIFY(s_ephemeron_edges && &s_ephemeron_edges->visitor == &visitor);
    auto values = s_ephemeron_edges->waiting.take(&key);
    if (values.has_value())
        for (auto* value : *values)
            visitor.visit(value);
}
}
'''

def heap(text):
    anchor = 'namespace GC {'
    if text.count(anchor) != 1: raise ValueError('unique GC namespace required')
    text = '#include "EphemeronEdges.h"\n' + text.replace(anchor, CONTEXT+'\n'+anchor, 1)
    old = '            m_work_queue.take_last()->visit_edges(*this);'
    if text.count(old) != 1: raise ValueError('unique marking queue required')
    text = text.replace(old, '''            auto cell = m_work_queue.take_last();
            mark_ephemeron_values(*this, *cell);
            cell->visit_edges(*this);''')
    old = '    MarkingVisitor visitor(*this, roots, all_live_heap_blocks);\n    visitor.mark_all_live_cells();'
    if text.count(old) != 1: raise ValueError('unique marking visitor lifetime required')
    return text.replace(old, '''    MarkingVisitor visitor(*this, roots, all_live_heap_blocks);
    VERIFY(!s_ephemeron_edges);
    EphemeronEdges edges { visitor, {} };
    s_ephemeron_edges = &edges;
    visitor.mark_all_live_cells();
    s_ephemeron_edges = nullptr;''')

def weak_map(text):
    old = '    for (auto& entry : m_values)\n        visitor.visit(entry.value);'
    if text.count(old) != 1: raise ValueError('unique weak value traversal required')
    return '#include "EphemeronEdges.h"\n' + text.replace(old, '''    for (auto& entry : m_values) {
        if (entry.value.is_cell())
            GC::visit_ephemeron(visitor, *entry.key, entry.value.as_cell());
    }''')

def compile_weak_map(database, output, arch, environment):
    row, flags, _ = load(database, arch)
    authenticate(flags)
    heaps = [r for r in json.loads(Path(database).read_text()) if r['file'].endswith('/LibGC/Heap.cpp')]
    if len(heaps) != 1: raise ValueError('one native engine source root required')
    source = Path(heaps[0]['file']).parent.parent/'LibJS/Runtime/WeakMap.cpp'
    if sha(source) != WEAK_MAP: raise ValueError('WeakMap SDK source changed')
    generated = Path(output)/'WeakMap.cpp'; generated.write_text(weak_map(source.read_text()))
    obj = Path(output)/'WeakMap.o'
    flags.insert(1, '-I'+str(Path(__file__).resolve().parent))
    flags[flags.index('-c')+1] = str(generated); flags[flags.index('-o')+1] = str(obj)
    command = ['ccache', *flags]
    (Path(output)/'WeakMap-command.json').write_text(json.dumps(command, indent=2)+'\n')
    subprocess.run(command, cwd=row['directory'], env=environment, check=True)
    return dict(source=sha(source), recipe=sha(__file__), generated=sha(generated), object=sha(obj))

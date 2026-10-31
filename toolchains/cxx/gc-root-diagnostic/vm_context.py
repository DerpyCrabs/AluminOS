"""Second diagnostic stage: identify the VM execution-context root source."""
import argparse
import importlib.util
from pathlib import Path

HERE = Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location('gc_context_prepare', HERE/'prepare.py')
base = importlib.util.module_from_spec(spec)
spec.loader.exec_module(base)
VM_SOURCE = '3bec660052a0c4da67441db2875e9ee923abf3fe722d626cf67319a56fa0ef48'
VM_ARCHIVE = '07923eeadc2c2ac07144d760f60fa89a91ea01a16a45a367d742599495b116d4'
VM_MEMBER = 'bbdac3d98246de6e0855b992403962d68c9efae92dabfe3cd7f2ff5eee11527d'
BRIDGE = '''static thread_local HashTable<HeapBlock*> const* native_diagnostic_blocks;
extern "C" bool aluminos_gc_root_is_outside(uintptr_t);
extern "C" bool aluminos_gc_root_is_outside(uintptr_t pointer)
{
    return pointer && native_diagnostic_blocks
        && !native_diagnostic_blocks->contains(HeapBlock::from_cell(reinterpret_cast<Cell const*>(pointer)));
}

'''
TRACE = '''    ExecutionContext* context { nullptr };
    void trace(GC::Cell const* cell, unsigned source, FlatPtr span = 0, size_t count = 0, size_t index = 0, u64 encoded = 0)
    {
        if (!aluminos_gc_root_is_outside(reinterpret_cast<uintptr_t>(cell)))
            return;
        AluminosRetention12::Log log("AluminOS-vm-invalid-root");
        log.field("context", reinterpret_cast<FlatPtr>(context));
        log.field("cell", reinterpret_cast<FlatPtr>(cell));
        log.field("source", source);
        log.field("span", span);
        log.field("count", count);
        log.field("index", index);
        log.field("encoded", encoded);
        if (context) {
            auto owned = context->registers_and_constants_and_locals_and_arguments_span();
            log.field("owned", reinterpret_cast<FlatPtr>(owned.data()));
            log.field("owned-count", owned.size());
            log.field("args", reinterpret_cast<FlatPtr>(context->arguments.data()));
            log.field("arg-count", context->arguments.size());
            log.field("function", reinterpret_cast<FlatPtr>(context->function.ptr()));
            log.field("realm", reinterpret_cast<FlatPtr>(context->realm.ptr()));
            log.field("lexical", reinterpret_cast<FlatPtr>(context->lexical_environment.ptr()));
            log.field("variable", reinterpret_cast<FlatPtr>(context->variable_environment.ptr()));
            log.field("rare", reinterpret_cast<FlatPtr>(context->m_rare_data.ptr()));
        }
        log.emit();
    }
'''


def once(source, old, new):
    if source.count(old) != 1:
        raise ValueError('unique exact VM diagnostic anchor required')
    return source.replace(old, new)


def heap_transform(source):
    transformed = base.transform(source)
    transformed = once(transformed, base.HELPER, BRIDGE + base.HELPER)
    return once(transformed, '    m_gather_embedder_roots(roots);', '''    {
        TemporaryChange diagnostic_scope(native_diagnostic_blocks, static_cast<HashTable<HeapBlock*> const*>(&all_live_heap_blocks));
        m_gather_embedder_roots(roots);
    }''')


def vm_transform(source):
    source = once(source, 'namespace JS {', '#include <retention-log.h>\nextern "C" bool aluminos_gc_root_is_outside(uintptr_t);\n\nnamespace JS {')
    source = once(source, 'struct ExecutionContextRootsCollector : public Cell::Visitor {', 'struct ExecutionContextRootsCollector : public Cell::Visitor {\n' + TRACE)
    source = once(source, '        roots.set(&cell);', '        trace(&cell, 0);\n        roots.set(&cell);')
    source = once(source, '''            if (value.is_cell())
                roots.set(value.as_cell());''', '''            if (value.is_cell()) {
                auto& cell = value.as_cell();
                trace(&cell, 1, reinterpret_cast<FlatPtr>(values.data()), values.size(), &value - values.data(), bit_cast<u64>(value));
                roots.set(cell);
            }''')
    source = once(source, '            ExecutionContextRootsCollector visitor;', '            ExecutionContextRootsCollector visitor;\n            visitor.context = execution_context;')
    anchor = '''    for (auto& job : m_promise_jobs)
        roots.set(job, GC::HeapRoot { .type = GC::HeapRoot::Type::VM });'''
    return once(source, anchor, anchor + '''
    ExecutionContextRootsCollector final_diagnostic;
    for (auto const& [cell, origin] : roots) {
        (void)origin;
        final_diagnostic.trace(cell, 2);
    }''')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ('sdk', 'parent', 'output'): parser.add_argument(name, type=Path)
    args = parser.parse_args()
    sdk, parent, output = args.sdk.resolve(strict=True), args.parent.resolve(strict=True), args.output.resolve()
    if output.exists(): raise ValueError('fresh diagnostic output required')
    output.mkdir(parents=True)
    base.compile_component(sdk, parent, output/'heap', 'Libraries/LibGC/Heap.cpp', base.SOURCE,
        'liblagom-gc.a', base.ARCHIVE, 'Heap.cpp.o', base.MEMBER, heap_transform)
    base.compile_component(sdk, parent, output/'vm', 'Libraries/LibJS/Runtime/VM.cpp', VM_SOURCE,
        'liblagom-js.a', VM_ARCHIVE, 'VM.cpp.o', VM_MEMBER, vm_transform)
    base.record(output/'vm-diagnostic.json', dict(recipe=base.sha(__file__), source=VM_SOURCE,
        mode='logging only; no root suppression or pointer decoding change'))

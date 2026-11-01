"""Give each engine heap its own cell allocator lists without changing ABI layout."""
import json
from pathlib import Path
import shlex
import subprocess
from compile_inputs import authenticate,target,sha
SOURCE='bc10dbfcc12b7cd28a238fe4a915ce05c474125b3891ccc1b79fcb7a8f51578d'
HEADER='22b26646e838100af5271059a627d4d3ed2cdd276682bb4a11a186bfeb7451b3'
CONTEXT='''
struct HeapAllocators {
    Heap& heap;
    HashMap<CellAllocator const*, NonnullOwnPtr<CellAllocator>> owned;
};
// Explicit heap lifetime, not a TLS destructor: TLS destruction order must not
// destroy allocators before the VM has finalized its cells and render workers.
static thread_local HeapAllocators* s_heap_allocators;
void create_heap_allocators(Heap& heap)
{
    VERIFY(!s_heap_allocators);
    s_heap_allocators = new HeapAllocators { heap, {} };
}
void destroy_heap_allocators(Heap& heap)
{
    VERIFY(s_heap_allocators && &s_heap_allocators->heap == &heap);
    for (auto& entry : s_heap_allocators->owned) {
        if (entry.value->m_list_node.is_in_list())
            entry.value->m_list_node.remove();
    }
    delete s_heap_allocators;
    s_heap_allocators = nullptr;
}
Cell* CellAllocator::allocate_cell(Heap& heap)
{
    VERIFY(s_heap_allocators && &s_heap_allocators->heap == &heap);
    auto& allocator = s_heap_allocators->owned.ensure(this, [&] {
        return make<CellAllocator>(m_cell_size, m_class_name,
            m_overrides_must_survive_garbage_collection, m_overrides_finalize);
    });
    return allocator->allocate_owned_cell(heap);
}
'''

def heap(text):
    changes={
        'static Heap* s_the;':'static thread_local Heap* s_the;',
        '    return *s_the;':'    VERIFY(s_the);\n    return *s_the;',
        '    s_the = this;':'    VERIFY(!s_the);\n    create_heap_allocators(*this);\n    s_the = this;',
        '    collect_garbage(CollectionType::CollectEverything);':'    VERIFY(s_the == this);\n    collect_garbage(CollectionType::CollectEverything);\n    destroy_heap_allocators(*this);\n    s_the = nullptr;',
    }
    for old,new in changes.items():
        if text.count(old)!=1:raise ValueError('unique heap lifetime anchor required: '+old)
        text=text.replace(old,new)
    return '#include "HeapAllocators.h"\n'+text

def allocator(text):
    signature='Cell* CellAllocator::allocate_cell(Heap& heap)'
    if text.count(signature)!=1 or text.count('namespace GC {')!=1:raise ValueError('unique allocator implementation required')
    return '#include "HeapAllocators.h"\n#include <AK/HashMap.h>\n'+text.replace(signature,'Cell* CellAllocator::allocate_owned_cell(Heap& heap)').replace('namespace GC {','namespace GC {\n'+CONTEXT)

def allocator_header(text):
    declaration='    Cell* allocate_cell(Heap&);'
    if text.count(declaration)!=1:raise ValueError('unique cell allocator declaration required')
    return text.replace(declaration,declaration+'\nprivate:\n    Cell* allocate_owned_cell(Heap&);\npublic:')

def compile_allocators(database,output,arch,environment):
    rows=[r for r in json.loads(Path(database).read_text()) if r['file'].endswith('/LibGC/CellAllocator.cpp')]
    if len(rows)!=1:raise ValueError('one CellAllocator compile command required')
    row=rows[0];flags=shlex.split(row['command']);target(flags,arch);authenticate(flags)
    source=Path(row['file']);header=source.with_suffix('.h')
    if sha(source)!=SOURCE or sha(header)!=HEADER:raise ValueError('CellAllocator SDK source/header changed')
    include=Path(output)/'allocator-headers';copy=include/'LibGC/CellAllocator.h';copy.parent.mkdir(parents=True,exist_ok=True)
    copy.write_text(allocator_header(header.read_text()))
    generated=Path(output)/'CellAllocator.cpp';generated.write_text(allocator(source.read_text()))
    obj=Path(output)/'CellAllocator.o'
    flags[1:1]=['-I'+str(include),'-I'+str(Path(__file__).resolve().parent)]
    flags[flags.index('-c')+1]=str(generated);flags[flags.index('-o')+1]=str(obj)
    command=['ccache',*flags]
    (Path(output)/'CellAllocator-command.json').write_text(json.dumps(command,indent=2)+'\n')
    subprocess.run(command,cwd=row['directory'],env=environment,check=True)
    return dict(source=sha(source),header=sha(header),recipe=sha(__file__),generated=sha(generated),object=sha(obj))

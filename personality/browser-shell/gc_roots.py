"""Preserve native root enumeration and initialize the complete register buffer.

setjmp writes register state, not the optional signal-mask storage/padding.
The collector scans sizeof(jmp_buf), so every byte must have a defined value.
"""
import importlib.util
import json
from pathlib import Path
import shlex
import subprocess
from compile_inputs import authenticate, target, sha

ROOT = Path(__file__).resolve().parents[2]
SOURCES = {
    'x86_64': '6b07815f2ed65046a2904d3cb73d3f82eb65e17f306728ce31e399b38a93fa35',
    'aarch64': '74308365e9b5334b950360ca4f29c1ed314d970d5759391df6cf50934f3cf472',
}


def patch(text):
    spec = importlib.util.spec_from_file_location('gc_enumeration', ROOT/'toolchains/cxx/arm-browser/gc-enumeration/prepare.py')
    enumeration = importlib.util.module_from_spec(spec); spec.loader.exec_module(enumeration)
    if text.count(enumeration.OLD) != 1 or text.count('    jmp_buf buf;') != 1:
        raise ValueError('exact root enumeration and one register snapshot required')
    text = text.replace(enumeration.OLD, enumeration.NEW).replace('    jmp_buf buf;', '    jmp_buf buf {};')
    start = '    for (size_t i = 0; i < ((size_t)sizeof(buf)) / sizeof(FlatPtr); ++i)'
    end = '    for (auto& vector : m_conservative_vectors) {'
    if text.count(start) != 1 or text.count(end) != 1:
        raise ValueError('unique conservative native stack scan required')
    begin = text.index(start); finish = text.index(end, begin)
    scan = text[begin:finish]
    text = text[:begin] + """    // Consume the declaration at root gathering. Post-GC tasks and nested
    // future collections must use normal conservative scanning again.
    bool native_stack_has_roots = s_native_safepoint_heap != this;
    if (!native_stack_has_roots)
        s_native_safepoint_heap = nullptr;
    if (native_stack_has_roots) {
""" + ''.join('    '+line if line.strip() else line for line in scan.splitlines(keepends=True)) + '    }\n\n' + text[finish:]
    return '#include "GCSafepoint.h"\nstatic thread_local GC::Heap* s_native_safepoint_heap = nullptr;\n' + text + """

void AluminOSShell::collect_at_safepoint(GC::Heap& heap)
{
    VERIFY(!s_native_safepoint_heap);
    s_native_safepoint_heap = &heap;
    heap.collect_garbage();
    // A deferred collection may not have gathered roots at all.
    s_native_safepoint_heap = nullptr;
}
"""


def compile_collector(database, output, arch, environment):
    rows = [r for r in json.loads(Path(database).read_text()) if r['file'].endswith('/LibGC/Heap.cpp')]
    if len(rows) != 1: raise ValueError('one native Heap compile command required')
    row = rows[0]; flags = shlex.split(row['command']); target(flags, arch); authenticate(flags)
    source = Path(row['file'])
    if sha(source) != SOURCES[arch]: raise ValueError('Heap SDK source changed')
    from heap_context import heap
    import ephemerons
    generated = Path(output)/'Heap.cpp'; generated.write_text(heap(ephemerons.heap(patch(source.read_text()))))
    obj = Path(output)/'Heap.o'
    flags.insert(1, '-I'+str(Path(__file__).resolve().parent))
    flags[flags.index('-c')+1] = str(generated); flags[flags.index('-o')+1] = str(obj)
    command = ['ccache', *flags]
    (Path(output)/'Heap-command.json').write_text(json.dumps(command, indent=2)+'\n')
    subprocess.run(command, cwd=row['directory'], env=environment, check=True)
    return dict(source=sha(source), recipe=sha(__file__), generated=sha(generated), object=sha(obj))

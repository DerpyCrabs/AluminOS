"""Build actual pinned LibGC on the runner and exercise concurrent collectors.

Usage: python3 tests/engine-contexts/run_collector.py /path/to/native-sdk
All generated sources, binaries and failed runs are retained under target/.
"""
import concurrent.futures
import json
import os
from pathlib import Path
import resource
import shlex
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT/'personality/browser-shell'))
import gc_roots
import heap_context
from compile_inputs import sha


def main():
    sdk = Path(sys.argv[1]).resolve()
    source = sdk/'native-source/ladybird'
    database = sdk/'build/host-lagom-tools/compile_commands.json'
    row = next(r for r in json.loads(database.read_text()) if r['file'].endswith('/AK/JsonObject.cpp'))
    parent = ROOT/'target/engine-context-tests'
    parent.mkdir(parents=True, exist_ok=True)
    output = Path(tempfile.mkdtemp(prefix='collector-', dir=parent))
    print(output, flush=True)
    resource.setrlimit(resource.RLIMIT_CORE, (0, 0))
    env = dict(os.environ, LD_LIBRARY_PATH=str(sdk/'host/usr/lib/aarch64-linux-gnu'))
    headers = output/'include/LibGC'
    headers.mkdir(parents=True)
    header = source/'Libraries/LibGC/CellAllocator.h'
    if sha(header) != heap_context.HEADER:
        raise ValueError('CellAllocator header changed')
    (headers/'CellAllocator.h').write_text(heap_context.allocator_header(header.read_text()))
    flags = shlex.split(row['command'])
    for option in ('-c', '-o'):
        index = flags.index(option)
        del flags[index:index+2]
    flags[1:1] = ['-I'+str(headers.parent), '-I'+str(ROOT/'personality/browser-shell'),
              '-I'+str(sdk/'build/x86_64-browser/Libraries')]
    sources = []
    for original in sorted((source/'Libraries/LibGC').glob('*.cpp')):
        text = original.read_text()
        if original.name == 'Heap.cpp':
            if sha(original) != gc_roots.SOURCES['x86_64']:
                raise ValueError('Heap source changed')
            text = heap_context.heap(gc_roots.patch(text))
        elif original.name == 'CellAllocator.cpp':
            if sha(original) != heap_context.SOURCE:
                raise ValueError('CellAllocator source changed')
            text = heap_context.allocator(text)
        generated = output/original.name
        generated.write_text(text)
        sources.append(generated)
    sources.append(source/'Libraries/LibCore/ElapsedTimer.cpp')
    sources.append(Path(__file__).parent/'fixtures/collector.cpp')

    def compile_one(path, directory=output):
        obj = directory/(path.stem+'.o')
        command = [*flags, '-c', str(path), '-o', str(obj)]
        (directory/(path.stem+'-command.json')).write_text(json.dumps(command))
        with (directory/(path.stem+'-build.log')).open('w') as log:
            subprocess.run(command, env=env, cwd=row['directory'], stdout=log, stderr=subprocess.STDOUT, check=True)
        return obj

    with concurrent.futures.ThreadPoolExecutor(max_workers=8) as pool:
        objects = list(pool.map(compile_one, sources))
    def link_run(directory, selected, expected=None):
        binary = directory/'collector'
        command = [flags[0], *map(str, selected), '-Wl,--start-group',
               str(sdk/'build/host-lagom-tools/lib/liblagom-coreminimal.a'),
               str(sdk/'build/host-lagom-tools/lib/liblagom-ak.a'),
               str(sdk/'host-browser/lib/libsimdutf.a'),
               '-Wl,--end-group', '-pthread', '-ldl', '-lm', '-o', str(binary)]
        (directory/'link-command.json').write_text(json.dumps(command))
        with (directory/'link.log').open('w') as log:
            subprocess.run(command, env=env, stdout=log, stderr=subprocess.STDOUT, check=True)
        with (directory/'run.log').open('w') as log:
            result = subprocess.run([str(binary)], env=env, stdout=log, stderr=subprocess.STDOUT, timeout=60)
        if expected is None:
            result.check_returncode()
        elif result.returncode == 0 or expected not in (directory/'run.log').read_text():
            raise AssertionError('negative control did not catch ownership violation: '+str(directory))

    link_run(output, objects)
    # Revert each production ownership fix independently. Serialize first
    # allocation/heap construction in the fixture so these fail at an ownership
    # assertion rather than depending on undefined concurrent list mutation.
    variants = [
        ('global-heap', 'Heap', (output/'Heap.cpp').read_text()
            .replace('static thread_local Heap* s_the;', 'static Heap* s_the;')
            .replace('    VERIFY(!s_the);\n', ''), '&GC::Heap::the() == heap.get()'),
        ('shared-blocks', 'CellAllocator', (output/'CellAllocator.cpp').read_text()
            .replace('return allocator->allocate_owned_cell(heap);',
                     '(void)allocator; return allocate_owned_cell(heap);'), '&keep->heap() == heap.get()'),
    ]
    for name, stem, text, expected in variants:
        case = output/name
        case.mkdir()
        path = case/(stem+'.cpp')
        path.write_text(text)
        replacement = compile_one(path, case)
        link_run(case, [replacement if obj.stem == stem else obj for obj in objects], expected)
    print('PASS: 8 concurrent real collectors, 20 heap lifetimes, 1,024,000 transient cells; both negative controls rejected')

if __name__ == '__main__':
    main()

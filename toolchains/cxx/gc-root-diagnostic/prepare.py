"""Prepare a diagnostic-only Heap member, preserving the GC/root algorithms."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import shlex
import subprocess

SOURCE = '74308365e9b5334b950360ca4f29c1ed314d970d5759391df6cf50934f3cf472'
PARENT = '55c3eb4425b5b7a98f0ef921a54b381af95e6fe924480dbffdd8bab1346ea0e4'
ARCHIVE = '766a86bffacae84331997836c240596d1d20659f81158a3d1fa0ddfd0fb39acc'
MEMBER = '9dca762972512cac2a4abd7f3b6e2b4c5555d619da6572c40b251b933954a143'
DATABASE = '8c379556e3fe4ddc9bb50d994d832a377e8eeaec0a9bad6320f4b85a62c038a9'
COMPILER = '4060e277c6c20c389669d58a15505ba6e663c358020a0a32700a63b9169173c1'
SIGNATURE = 'void Heap::gather_roots(HashMap<Cell*, HeapRoot>& roots, HashTable<HeapBlock*>& all_live_heap_blocks)'
HELPER = '''// Diagnostic only: retain invalid roots unchanged for the ordinary collector.
static void trace_native_invalid_roots(HashMap<Cell*, HeapRoot> const& roots, HashTable<HeapBlock*> const& blocks, unsigned stage)
{
    for (auto const& [cell, origin] : roots) {
        if (!cell || blocks.contains(HeapBlock::from_cell(cell)))
            continue;
        AluminosRetention12::Log log("AluminOS-gc-invalid-root");
        log.field("stage", stage);
        log.field("kind", static_cast<unsigned>(origin.type));
        log.field("cell", reinterpret_cast<FlatPtr>(cell));
        log.field("location", reinterpret_cast<FlatPtr>(origin.location));
        log.emit();
    }
}

'''


def sha(path):
    return hashlib.sha256(Path(path).read_bytes()).hexdigest()


def record(path, value):
    path.write_text(json.dumps(value, indent=2) + '\n')


def transform(source):
    if source.count(SIGNATURE) != 1 or 'trace_native_invalid_roots' in source:
        raise ValueError('unique unchanged gather function required')
    source = source.replace(SIGNATURE, HELPER + SIGNATURE)
    replacements = [
        ('    m_gather_embedder_roots(roots);', 1),
        ('    gather_conservative_roots(roots, all_live_heap_blocks);', 2),
        ('        roots.set(root.cell(), HeapRoot { .type = HeapRoot::Type::Root, .location = &root.source_location() });', 3),
        ('        vector.gather_roots(roots);', 4),
        ('        hash_map.gather_roots(roots);', 5),
    ]
    for anchor, stage in replacements:
        if source.count(anchor) != 1:
            raise ValueError('exact root stage required: ' + str(stage))
        source = source.replace(anchor, anchor + '\n    trace_native_invalid_roots(roots, all_live_heap_blocks, ' + str(stage) + ');')
    return source


def compile_component(sdk, parent, output, relative, source_sha, archive_name, archive_sha, member, member_sha, transform_source):
    if output.exists() or output.is_relative_to(sdk) or output.is_relative_to(parent):
        raise ValueError('fresh external output required')
    source = sdk/'native-source/ladybird'/relative
    database = sdk/'build/aarch64-browser/compile_commands.json'
    compiler = sdk/'host/usr/lib/llvm-19/bin/clang++'
    for path, expected in [(source, source_sha), (database, DATABASE), (compiler, COMPILER),
                           (parent/'descriptor.json', PARENT), (parent/archive_name, archive_sha)]:
        if sha(path) != expected:
            raise ValueError('pinned diagnostic input differs: ' + str(path))
    names = subprocess.check_output(['ar', 't', str(parent/archive_name)], text=True).splitlines()
    if names.count(member) != 1:
        raise ValueError('one predecessor member required')
    original_member = subprocess.check_output(['ar', 'p', str(parent/archive_name), member])
    if hashlib.sha256(original_member).hexdigest() != member_sha:
        raise ValueError('predecessor member differs')
    rows = [r for r in json.loads(database.read_text()) if r['file'] == str(source)]
    if len(rows) != 1:
        raise ValueError('unique actual Heap command required')
    row = rows[0]
    original = shlex.split(row['command'])
    if original[0] != str(compiler) or original.count('-c') != 1 or original.count('-o') != 1:
        raise ValueError('actual compiler/source/output required')
    if '--target=aarch64-unknown-aluminos' not in original or '-mtp=el1' not in original:
        raise ValueError('existing ARM native ABI required')
    output.mkdir(parents=True)
    (output/'original.cpp').write_bytes(source.read_bytes())
    (output/('parent-'+member)).write_bytes(original_member)
    patched = output/Path(relative).name
    patched.write_text(transform_source(source.read_text()))
    env = dict(os.environ, LD_LIBRARY_PATH=str(sdk/'host/usr/lib/aarch64-linux-gnu'))
    for key in ('CPATH', 'C_INCLUDE_PATH', 'CPLUS_INCLUDE_PATH', 'LIBRARY_PATH'):
        env.pop(key, None)
    base = original.copy()
    base[base.index('-o')+1] = str(output/'base-rebuilt.o')
    record(output/'original-command.json', original)
    record(output/'base-command.json', base)
    with (output/'base.log').open('wb') as log:
        subprocess.run(base, cwd=row['directory'], env=env, stdout=log, stderr=subprocess.STDOUT, check=True)
    if sha(output/'base-rebuilt.o') != member_sha:
        raise ValueError('SDK does not reproduce actual predecessor; do not package')
    args = original.copy()
    args[args.index('-c')+1] = str(patched)
    args[args.index('-o')+1] = str(output/member)
    record(output/'command.json', args)
    with (output/'compile.log').open('wb') as log:
        subprocess.run(args, cwd=row['directory'], env=env, stdout=log, stderr=subprocess.STDOUT, check=True)
    record(output/'provenance.json', dict(source=sha(source), patched=sha(patched), predecessor=member_sha,
        object=sha(output/member), parent=PARENT, archive=archive_sha, compiler=COMPILER,
        database=DATABASE, recipe=sha(__file__), diagnostic_only=True, gc_algorithm_changed=False))


def prepare(sdk, parent, output):
    compile_component(sdk, parent, output, 'Libraries/LibGC/Heap.cpp', SOURCE,
                      'liblagom-gc.a', ARCHIVE, 'Heap.cpp.o', MEMBER, transform)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ('sdk', 'parent', 'output'):
        parser.add_argument(name, type=Path)
    args = parser.parse_args()
    prepare(args.sdk.resolve(strict=True), args.parent.resolve(strict=True), args.output.resolve())

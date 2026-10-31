#!/usr/bin/env python3
"""Compile an authenticated Document shadow-style fix; never edit/package the SDK."""
import argparse
import difflib
import hashlib
import json
import os
from pathlib import Path
import shlex
import subprocess
import sys
sys.dont_write_bytecode = True
SOURCE = '9521d108ae0819ee5ab0e3661d32c44dc33760a80306fef47a8038bdfa0aad4f'
DATABASE = '8c379556e3fe4ddc9bb50d994d832a377e8eeaec0a9bad6320f4b85a62c038a9'
COMPILER = '4060e277c6c20c389669d58a15505ba6e663c358020a0a32700a63b9169173c1'
RELATIVE = 'Libraries/LibWeb/DOM/Document.cpp'
MEMBER = 'Document.cpp.o'
TRANSFORMS = [
    ('bool children_need_inherited_style_update = !invalidation.is_none();',
     'bool children_need_inherited_style_update = !invalidation.is_none() || (!node.is_element() && needs_inherited_style_update);'),
    ('bool children_need_full_style_recompute = node_invalidation.rebuild_layout_tree;',
     'bool children_need_full_style_recompute = node_invalidation.rebuild_layout_tree || (!node.is_element() && parent_display_changed);'),
    ('if (needs_full_style_update || shadow_root->needs_style_update() || shadow_root->child_needs_style_update()) {',
     'if (needs_full_style_update || shadow_root->needs_style_update() || shadow_root->child_needs_style_update() || children_need_inherited_style_update || recompute_elements_depending_on_custom_properties || children_need_full_style_recompute) {'),
]


def sha(path): return hashlib.sha256(Path(path).read_bytes()).hexdigest()
def record(path, value): Path(path).write_text(json.dumps(value, indent=2)+'\n')


def transform(text):
    for old, new in TRANSFORMS:
        if text.count(old) != 1: raise ValueError('exact Document preimage required: '+old)
        text = text.replace(old, new)
    return text


def function(text):
    signature = '[[nodiscard]] static CSS::RequiredInvalidationAfterStyleChange update_style_recursively('
    start = text.index(signature); brace = text.index('\n{', start)+1
    depth = 1; end = brace+1
    while depth:
        depth += (text[end] == '{')-(text[end] == '}'); end += 1
    return text[start:end]+'\n'


def command(sdk, source, obj):
    database = sdk/'build/aarch64-browser/compile_commands.json'
    if sha(database) != DATABASE: raise ValueError('compile database changed')
    entries = [row for row in json.loads(database.read_text()) if row['file'].endswith('/'+RELATIVE)]
    if len(entries) != 1: raise ValueError('one exact Document compile row required')
    row = entries[0]; original = shlex.split(row['command'])
    compiler = sdk/'host/usr/lib/llvm-19/bin/clang++'
    if original[0] != str(compiler) or sha(compiler) != COMPILER: raise ValueError('pinned compiler required')
    if [arg for arg in original if arg.startswith('--target=')] != ['--target=aarch64-unknown-aluminos']: raise ValueError('ARM target required')
    if not all(arg in original for arg in ('-ffreestanding','-march=armv8-a','-mtp=el1','-mno-outline-atomics')): raise ValueError('pinned ARM ABI flags required')
    if original.count('-c') != 1 or original.count('-o') != 1: raise ValueError('one source and output required')
    args = original.copy(); args[args.index('-c')+1] = str(source); args[args.index('-o')+1] = str(obj)
    return row, original, args


def prepare(sdk, output):
    if output.exists() or output.is_relative_to(sdk): raise ValueError('new external output required')
    source = sdk/'native-source/ladybird'/RELATIVE
    if source.is_symlink() or sha(source) != SOURCE: raise ValueError('authenticated original Document required')
    output.mkdir(parents=True)
    original = output/'original.cpp'; original.write_bytes(source.read_bytes())
    patched = output/'Document.cpp'; patched.write_text(transform(source.read_text()))
    obj = output/MEMBER
    row, original_args, args = command(sdk, patched, obj)
    record(output/'original-command.json', original_args); record(output/'command.json', args)
    (output/'source.diff').write_text(''.join(difflib.unified_diff(original.read_text().splitlines(True), patched.read_text().splitlines(True), fromfile='original/Document.cpp', tofile='patched/Document.cpp')))
    env = dict(os.environ, LD_LIBRARY_PATH=str(sdk/'host/usr/lib/aarch64-linux-gnu'))
    for key in ('CPATH','C_INCLUDE_PATH','CPLUS_INCLUDE_PATH','LIBRARY_PATH'): env.pop(key, None)
    with (output/'compile.log').open('wb') as log:
        subprocess.run(args, cwd=row['directory'], env=env, stdout=log, stderr=subprocess.STDOUT, check=True)
    data = obj.read_bytes()
    if len(data) < 64 or data[:6] != b'\x7fELF\x02\x01' or data[16:20] != b'\x01\x00\xb7\x00': raise ValueError('ARM64 little-endian relocatable object required')
    provenance = dict(architecture='aarch64',archive='liblagom-web.a',member=MEMBER,
        original_source=str(source),original_source_sha256=SOURCE,source_sha256=sha(patched),object_sha256=sha(obj),
        compiler_sha256=COMPILER,database_sha256=DATABASE,command_sha256=sha(output/'command.json'),
        recipe_sha256=sha(__file__),original_unchanged=sha(source)==SOURCE)
    record(output/'provenance.json',provenance); print(json.dumps(provenance,indent=2))


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('sdk',type=Path); parser.add_argument('output',type=Path)
    args = parser.parse_args(); prepare(args.sdk.resolve(strict=True), args.output.resolve())

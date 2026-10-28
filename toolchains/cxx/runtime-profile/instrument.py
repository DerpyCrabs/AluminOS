#!/usr/bin/env python3
"""Copy an exactly pinned Ladybird tree and instrument six lexical boundaries.

No build or execution is performed. The source tree is never modified. Destination
must not exist. See integration-notes.md for coverage and integration requirements.
"""
import argparse
import hashlib
import json
from pathlib import Path
import re
import shutil

HASHES = {
    'Libraries/LibJS/Bytecode/Interpreter.cpp': '3bee9385b5a703d82979e5dac53318c1517264a949610ba37c2eb87769007c9d',
    'Libraries/LibGC/Heap.cpp': '74308365e9b5334b950360ca4f29c1ed314d970d5759391df6cf50934f3cf472',
    'Libraries/LibWeb/DOM/Document.cpp': '9521d108ae0819ee5ab0e3661d32c44dc33760a80306fef47a8038bdfa0aad4f',
    'Libraries/LibWeb/Painting/DisplayList.cpp': '1c11d68dd7007ba13e9c5780724a3c3186a54311acc95ca51fe8985ac1eef7d9',
}


def digest(data):
    return hashlib.sha256(data).hexdigest()


def once(text, before, after):
    if text.count(before) != 1:
        raise ValueError(f'expected exactly one anchor: {before!r}')
    return text.replace(before, after, 1)


def scope(category, indent='    '):
    return f'{indent}AluminosRuntimeProfile::Scope aluminos_runtime_profile_scope {{ AluminosRuntimeProfile::Category::{category} }};\n'


def transform(name, text, header):
    if 'AluminosRuntimeProfile::' in text:
        raise ValueError(f'already instrumented: {name}')
    if name.endswith('Interpreter.cpp'):
        anchor = 'void Interpreter::run_bytecode(size_t entry_point)\n{\n'
        text = once(text, anchor, anchor + scope('JS'))
    elif name.endswith('Heap.cpp'):
        # Preserve every operation and logging path. Lift the deferral predicate
        # out of the collection-only block so a scope can span both collection
        # types, and close the new lexical block before diagnostic dumping.
        text = once(text,
            '        if (collection_type == CollectionType::CollectGarbage) {\n            if (m_gc_deferrals) {\n',
            '        if (collection_type == CollectionType::CollectGarbage && m_gc_deferrals) {\n')
        start = text.index('        if (collection_type == CollectionType::CollectGarbage && m_gc_deferrals) {\n')
        end = text.index('            HashMap<Cell*, HeapRoot> roots;\n', start)
        deferred = text[start:end]
        # Remove one indentation level from the original inner if body.
        lines = deferred.splitlines(keepends=True)
        deferred = lines[0] + ''.join(line[4:] if line.startswith('    ') else line for line in lines[1:])
        text = text[:start] + deferred + '\n        {\n' + scope('GC', '            ') + '        if (collection_type == CollectionType::CollectGarbage) {\n' + text[end:]
        core_start = text.index('        if (collection_type == CollectionType::CollectGarbage) {\n', start)
        core_end = text.index('        sweep_dead_cells(print_report, collection_measurement_timer);\n', core_start) + len('        sweep_dead_cells(print_report, collection_measurement_timer);\n')
        text = text[:core_start] + ''.join('    ' + line if line.strip() else line for line in text[core_start:core_end].splitlines(keepends=True)) + text[core_end:]
        text = once(text,
            '            sweep_dead_cells(print_report, collection_measurement_timer);\n\n        if (print_report)\n',
            '            sweep_dead_cells(print_report, collection_measurement_timer);\n        }\n\n        if (print_report)\n')
    elif name.endswith('Document.cpp'):
        anchor = '    // Clear text blocks cache so we rebuild them on the next find action.\n'
        text = once(text, anchor, scope('Layout') + '\n' + anchor)
        anchor = '    // Fetch the viewport rect once, instead of repeatedly, during style computation.\n'
        text = once(text, anchor, scope('Style') + '\n' + anchor)
        anchor = '    auto display_list = Painting::DisplayList::create(page().client().device_pixels_per_css_pixel());\n'
        text = once(text, anchor, scope('PaintRecord') + '\n' + anchor)
    elif name.endswith('DisplayList.cpp'):
        anchor = 'void DisplayListPlayer::execute(DisplayList& display_list, ScrollStateSnapshotByDisplayList&& scroll_state_snapshot_by_display_list, RefPtr<Gfx::PaintingSurface> surface)\n{\n'
        text = once(text, anchor, anchor + scope('Raster'))
    else:
        raise ValueError(name)
    # Header path is deliberately explicit: build owner supplies its include root.
    at = text.index('#include ')
    return text[:at] + f'#include <{header}>\n' + text[at:]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--source', type=Path, required=True)
    parser.add_argument('--destination', type=Path, required=True)
    parser.add_argument('--profile-header', required=True, help='C++ include path, e.g. AluminosRuntimeProfile/profile.h')
    args = parser.parse_args()
    if not re.fullmatch(r'[A-Za-z0-9_./-]+', args.profile_header) or '..' in args.profile_header.split('/'):
        parser.error('profile header must be a plain include path without parent traversal')
    source = args.source.resolve(strict=True)
    destination = args.destination.absolute()
    resolved_destination = destination.resolve()
    if destination.exists() or destination.is_symlink():
        parser.error('destination must not exist')
    if source == resolved_destination or source in resolved_destination.parents or resolved_destination in source.parents:
        parser.error('source and destination must be disjoint trees')
    transformed = {}
    # Validate all source bytes and all anchors before creating any output.
    for name, expected in HASHES.items():
        path = source / name
        if any(part.is_symlink() for part in (path, *path.parents) if part != source and source in part.parents) or not path.resolve().is_relative_to(source):
            parser.error(f'instrumented source must be an in-tree regular file: {name}')
        data = path.read_bytes()
        if digest(data) != expected:
            parser.error(f'source hash mismatch: {name}: {digest(data)} != {expected}')
        transformed[name] = transform(name, data.decode('utf-8'), args.profile_header).encode('utf-8')
    # Preserve symlinks rather than traversing outside the tree while copying.
    # Instrumented files above are required to resolve inside the source tree.
    shutil.copytree(source, destination, symlinks=True)
    manifest = {
        'schema': 1,
        'source': str(source),
        'destination': str(resolved_destination),
        'profile_header': args.profile_header,
        'files': [],
        'categories': ['JS', 'GC', 'Style', 'Layout', 'PaintRecord', 'Raster'],
        'presentation_instrumented': False,
    }
    for name, data in transformed.items():
        (destination / name).write_bytes(data)
        manifest['files'].append({'path': name, 'source_sha256': HASHES[name], 'transformed_sha256': digest(data)})
    (destination / 'aluminos-runtime-profile-transform.json').write_text(json.dumps(manifest, indent=2) + '\n')
    print(json.dumps(manifest, indent=2))


if __name__ == '__main__':
    main()

#!/usr/bin/env python3
"""Prepare Mesa's MIT NVIDIA image-layout library for the native SDK."""
import json
import re
import subprocess
from pathlib import Path

from target_bindings import binding_c_args, target_command
from target_nak_c import write_changed
from generated import generate_files


def adapt_nil(text):
    if 'SPDX-License-Identifier: MIT' not in text:
        raise ValueError('expected MIT NIL source')
    text = text.replace('use std::panic;', 'use crate::runtime::panic;')
    for name in ('cmp', 'ffi', 'marker', 'mem', 'ops', 'ptr', 'slice'):
        text = re.sub(r'\bstd::' + name + r'\b', 'core::' + name, text)
    text = text.replace('scaled.clamp(0.0, scaled_max).round()',
                        'unsafe { crate::runtime::roundf(scaled.clamp(0.0, scaled_max)) }')
    if 'std::' in text:
        raise ValueError('unhandled NIL standard-library dependency')
    return text


def run(work, sdk, env):
    source = work / 'target-source'
    nil = source / 'src/nouveau/nil'
    out = work / 'target-nil'
    out.mkdir(exist_ok=True)
    for path in nil.glob('*.rs'):
        text = adapt_nil(path.read_text())
        if path.name == 'lib.rs':
            text = '#![no_std]\nextern crate alloc;\nmod runtime;\n' + text
        write_changed(out / path.name, text.encode())
    write_changed(out / 'compile_guard.rs', Path(__file__).with_name('compile_guard.rs').read_bytes())
    write_changed(out / 'runtime.rs', b'#[path = "compile_guard.rs"] pub mod panic;\n'
                  b'unsafe extern "C" { pub fn roundf(x: f32) -> f32; }\n')
    generate_files(['python3', str(nil / 'nil_format_table_gen.py'), '--csv', str(nil / 'nil_formats.csv'),
                    '--out-h', str(out / 'nil_format_table.h'), '--out-c', str(out / 'nil_format_table.c')],
                   [out / 'nil_format_table.h', out / 'nil_format_table.c'], env=env)
    entries = json.loads((work / 'target-build/compile_commands.json').read_text())
    entry = next(item for item in entries if item['file'].endswith('/nir.c'))
    includes = ['-I' + str(out), '-I' + str(source / 'src/nouveau/headers'),
                '-I' + str(source / 'src/nouveau/headers/nvidia/classes')]
    args = binding_c_args(target_command(entry, out / 'unused.o', out / 'unused.c')) + includes
    bindings = work / 'target-nil-bindings'
    bindings.mkdir(exist_ok=True)
    options = []
    for name in ('util_format_description', 'util_format_get_blocksize', 'util_format_is_compressed',
                 'util_format_is_pure_integer', 'util_format_is_srgb'):
        options += ['--allowlist-function', name]
    for name in ('nil_format_support_flags', 'nv_device_info', 'nv_device_type', 'nv_zcull_device_info',
                 'pipe_format', 'pipe_swizzle'):
        options += ['--allowlist-type', name]
    generate_files([str(work / 'target-host-tools/bin/bindgen'), str(nil / 'nil_bindings.h'),
                    '--output', str(bindings / 'lib.rs'), '--use-core', '--wrap-unsafe-ops',
                    '--raw-line', '#![no_std]', '--allowlist-var', 'nil_format_table',
                    '--no-prepend-enum-name', '--with-derive-default', '--rust-target', 'nightly',
                    '--rust-edition', '2021', '--experimental', '--wrap-static-fns',
                    '--wrap-static-fns-path', str(out / 'bindings.c'), *options, '--', *args],
                   [bindings / 'lib.rs', out / 'bindings.c'],
                   cwd=entry['directory'], env=env)
    text = (bindings / 'lib.rs').read_text()
    if 'DRM_IOCTL' in text or 'pub fn drm' in text or 'nouveau_ws_' in text:
        raise ValueError('kernel winsys leaked into NIL bindings')
    objects = []
    for name in ('nil_format_table', 'bindings'):
        obj = out / (name + '.o')
        generate_files(target_command(entry, obj, out / (name + '.c')) + includes +
                       ['-Wno-missing-prototypes'], [obj], cwd=entry['directory'], env=env)
        objects.append(str(obj))
    generate_files([str(sdk / 'host/usr/lib/llvm-19/bin/llvm-ar'), 'rcs', str(out / 'libnil_c.a'),
                    *objects], [out / 'libnil_c.a'], env=env)

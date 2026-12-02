#!/usr/bin/env python3
"""Build the upstream NAK C lowering passes for the native SDK, without winsys."""
import ast
import json
import os
from pathlib import Path
import shlex
import subprocess

from target_bindings import target_command
from generated import write_changed


def mesa_jobs():
    override = os.environ.get('ALUMINOS_MESA_JOBS')
    count = int(override) if override is not None else (os.cpu_count() or 4)
    return max(1, min(64, count))


def source_files(text):
    body = text.split('libnak_c_files = files(\n', 1)[1].split('\n)', 1)[0]
    names = ast.literal_eval('(' + body + ')')
    if not isinstance(names, tuple) or not all(isinstance(name, str) and '/' not in name for name in names):
        raise ValueError('unexpected upstream NAK source list')
    return [name for name in names if name.endswith('.c')]


def ninja_path(path):
    return str(path).replace('$', '$$').replace(' ', '$ ').replace(':', '$:')


def native_nil_config(text):
    # Generated declarations use fixed-width integers for modifiers. The DRM
    # ioctl header is unrelated to NAK/NIL's native image-layout interface.
    include = ', "drm-uapi/drm_fourcc.h"'
    if text.count(include) != 1: raise ValueError('upstream NIL includes changed')
    return text.replace(include, '')


def run(work, sdk, env):
    source = work / 'target-source'
    build = work / 'target-build'
    out = work / 'target-nak-c'
    out.mkdir(exist_ok=True)
    compiler = source / 'src/nouveau/compiler'
    cbindgen = work / 'target-host-tools/bin/cbindgen'
    if not cbindgen.exists():
        subprocess.run(['cargo', 'install', '--locked', '--version', '0.29.2', '--jobs', str(mesa_jobs()),
                        '--root', str(cbindgen.parent.parent), 'cbindgen'], check=True)
    if subprocess.check_output([str(cbindgen), '--version'], text=True).strip() != 'cbindgen 0.29.2':
        raise ValueError('unexpected cbindgen version')
    nil = source / 'src/nouveau/nil'
    config = out / 'nil-native.toml'
    write_changed(config, native_nil_config((nil / 'cbindgen.toml').read_text()).encode())
    subprocess.run([str(cbindgen), '-q', '--config', str(config), '--lang', 'c',
                    '--output', str(out / 'nil.h.tmp'), '--', str(nil / 'lib.rs')], check=True)
    write_changed(out / 'nil.h', (out / 'nil.h.tmp').read_bytes())
    subprocess.run(['python3', str(compiler / 'nak_nir_algebraic.py'), '-p',
                    str(source / 'src/compiler/nir'), '--out', str(out / 'nak_nir_algebraic.c.tmp')],
                   env=env, check=True)
    write_changed(out / 'nak_nir_algebraic.c', (out / 'nak_nir_algebraic.c.tmp').read_bytes())
    sources = [compiler / name for name in source_files((compiler / 'meson.build').read_text())]
    from compiler_layout import generate
    write_changed(out / 'compiler_layout.c', generate(source).encode())
    sources += [out / 'compiler_layout.c', out / 'nak_nir_algebraic.c', Path(__file__).with_name('fixtures') / 'compute_store.c']
    entries = json.loads((build / 'compile_commands.json').read_text())
    entry = next(item for item in entries if item['file'].endswith('/nir.c'))
    objects = []
    commands = []
    ninja = ['builddir = ' + ninja_path(out), 'rule cc', '  command = $command', '  depfile = $out.d', '  deps = gcc',
             'rule archive', '  command = ' + shlex.quote(str(sdk / 'host/usr/lib/llvm-19/bin/llvm-ar')) + ' rcs $out $in']
    for path in sources:
        obj = out / (path.stem + '.o')
        command = target_command(entry, obj, path)
        command += ['-I' + str(compiler), '-I' + str(source / 'src/nouveau/headers'),
                    '-I' + str(out), '-MD', '-MF', str(obj) + '.d', '-MT', str(obj)]
        ninja += ['build ' + ninja_path(obj) + ': cc ' + ninja_path(path),
                  '  command = ' + shlex.join(command).replace('$', '$$')]
        commands.append({'arguments': command, 'file': str(path), 'directory': entry['directory']})
        objects.append(obj)
    archive = out / 'libnak_c.a'
    ninja += ['build ' + ninja_path(archive) + ': archive ' + ' '.join(ninja_path(obj) for obj in objects)]
    write_changed(out / 'build.ninja', ('\n'.join(ninja) + '\n').encode())
    (out / 'compile_commands.json').write_text(json.dumps(commands, indent=2) + '\n')
    subprocess.run(['ninja', '-f', str(out / 'build.ninja'), '-j', str(mesa_jobs()), str(archive)],
                   cwd=entry['directory'], env=env, check=True)
    return archive

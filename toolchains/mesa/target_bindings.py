#!/usr/bin/env python3
"""Generate native NIR Rust/C bindings using the target SDK's actual C flags."""
import ast
import hashlib
import json
from pathlib import Path
import shlex
import shutil
import subprocess
import sys
import tarfile

from check_compiler import adapt_compiler
from check_rust import cached_archive
from generated import generate_files, write_changed

sys.path.append(str(Path(__file__).resolve().parents[1] / 'cxx/current'))
from target import architecture, abi_flags


def rust_target():
    if architecture() == 'x86_64':
        return str(Path(__file__).resolve().parents[2] / 'arch/x86_64/x86_64-unknown-none.json')
    return 'aarch64-unknown-none'


def meson_strings(text, name):
    body = text.split(name + ' = [\n', 1)[1].split('\n]', 1)[0]
    result = []
    for line in body.splitlines():
        line = line.strip()
        if not line or line.startswith('#') or line == 'bindgen_output_args,': continue
        values = ast.literal_eval('[' + line + ']')
        if not all(isinstance(value, str) for value in values):
            raise ValueError('nonliteral binding option in ' + name)
        result.extend(values)
    return result


def compiler_arguments_start(command):
    return 2 if Path(command[0]).name in ('ccache', 'sccache') else 1


def target_command(entry, output, source, includes=()):
    command = entry.get('arguments') or shlex.split(entry['command'])
    command = list(command)
    start = compiler_arguments_start(command)
    command[start:start] = ['-I' + str(directory) for directory in includes]
    for flag in ('-MD', '-MMD'):
        if flag in command: command.remove(flag)
    for flag in ('-MQ', '-MT', '-MF'):
        if flag in command:
            index = command.index(flag)
            del command[index:index + 2]
    command[command.index('-o') + 1] = str(output)
    command[command.index('-c') + 1] = str(source)
    return command


def binding_c_args(command):
    # Visibility controls exported ELF symbols, not C layout. Bindgen omits
    # hidden external declarations; upstream passes no visibility option here.
    args = [arg for arg in command[compiler_arguments_start(command):] if not arg.startswith('-fvisibility=')]
    for flag in ('-o', '-c'):
        index = args.index(flag)
        del args[index:index + 2]
    return args


def run(work, sdk, env):
    source = work / 'target-source'
    build = work / 'target-build'
    out = work / 'target-compiler-rust'
    out.mkdir(exist_ok=True)
    here = Path(__file__).resolve().parent
    tools = work / 'target-host-tools'
    bindgen = tools / 'bin/bindgen'
    if not bindgen.exists():
        # Bindgen is a host tool. Its Clang arguments describe the selected guest ABI.
        subprocess.run(['cargo', 'install', '--locked', '--version', '0.72.1', '--jobs', '4',
                        '--root', str(tools), 'bindgen-cli'], check=True)
    if subprocess.check_output([str(bindgen), '--version'], text=True).strip() != 'bindgen 0.72.1':
        raise ValueError('unexpected bindgen version')
    commands = json.loads((build / 'compile_commands.json').read_text())
    entry = next(item for item in commands if item['file'].endswith('/nir.c'))
    c_command = target_command(entry, out / 'bindings.o', out / 'bindings.c')
    c_args = binding_c_args(c_command)
    meson = (source / 'src/compiler/rust/meson.build').read_text()
    options = meson_strings(meson, '_compiler_bindgen_args')
    for name in meson_strings(meson, '_compiler_binding_types'):
        options += ['--allowlist-type', name]
    command = [str(bindgen), str(source / 'src/compiler/rust/bindings.h'),
               '--output', str(out / 'bindings.rs'), '--use-core', '--wrap-unsafe-ops',
               '--raw-line', '#![allow(non_camel_case_types, non_snake_case, non_upper_case_globals, unused_unsafe, improper_ctypes, unnecessary_transmutes)]', '--rust-target', 'nightly', '--rust-edition', '2021',
               '--experimental', '--wrap-static-fns', '--wrap-static-fns-path', str(out / 'bindings.c'),
               *options, '--', *c_args]
    binding_env = env
    generate_files(command, [out / 'bindings.rs', out / 'bindings.c'], cwd=entry['directory'], env=binding_env)
    generate_files([*c_command, '-Wno-missing-prototypes'], [out / 'bindings.o'], cwd=entry['directory'], env=env)
    generate_files(target_command(entry, out / 'errno.o', here / 'native_errno.c'), [out / 'errno.o'],
                   cwd=entry['directory'], env=env)
    generate_files(target_command(entry, out / 'rust_helpers.o', source / 'src/compiler/rust/rust_helpers.c'), [out / 'rust_helpers.o'],
                   cwd=entry['directory'], env=env)
    helpers = out / 'libcompiler_rust_helpers.a'
    generate_files([str(sdk / 'host/usr/lib/llvm-19/bin/llvm-ar'), 'rcs', str(helpers),
                    str(out / 'bindings.o'), str(out / 'errno.o'), str(out / 'rust_helpers.o')], [helpers], env=env)
    modules = [line.removeprefix('pub mod ').removesuffix(';')
               for line in (source / 'src/compiler/rust/lib.rs').read_text().splitlines()
               if line.startswith('pub mod ') and line != 'pub mod bindings;']
    for module in modules:
        original = source / ('src/compiler/rust/' + module + '.rs')
        write_changed(out / (module + '.rs'), adapt_compiler(original.read_text()).encode())
    write_changed(out / 'io.rs', (here / 'native_io.rs').read_bytes())
    write_changed(out / 'lib.rs', ('#![no_std]\n#[macro_use] extern crate alloc;\npub mod bindings;\npub mod io;\n'
        + '\n'.join('pub mod ' + module + ';' for module in modules) + '\n').encode())
    pins = json.loads((here / 'sources.json').read_text())
    pin = pins['hashbrown']
    archive = cached_archive(work, 'hashbrown', pin)
    with archive.open('rb') as stream:
        if hashlib.file_digest(stream, 'sha256').hexdigest() != pin['sha256']:
            raise ValueError('hashbrown SHA256 mismatch')
        stream.seek(0)
        with tarfile.open(fileobj=stream, mode='r:*') as tar: tar.extractall(work, filter='data')
    dependency = work / ('hashbrown-' + pin['version'])
    write_changed(out / 'Cargo.toml', f'''[workspace]
[package]
name = "aluminos-mesa-compiler"
version = "0.0.0"
edition = "2021"
[lib]
name = "compiler"
path = "lib.rs"
[dependencies]
hashbrown = {{ path = {str(dependency)!r}, default-features = false }}
[profile.release]
opt-level = 3
panic = "unwind"
'''.encode())
    target = rust_target()
    rust_env = dict(env, CARGO_TARGET_DIR=str(work / 'target-rust'))
    subprocess.run(['cargo', 'build', '--manifest-path', str(out / 'Cargo.toml'), '--release',
                    '-Zbuild-std=core,alloc', '-Zbuild-std-features=', '-Zjson-target-spec', '--target', str(target)],
                   env=rust_env, check=True)
    (out / 'receipt.json').write_text(json.dumps({
        'target': str(target), 'c_flags': c_args, 'bindgen': '0.72.1',
        'c_helpers': str(helpers), 'c_helpers_sha256': hashlib.sha256(helpers.read_bytes()).hexdigest(),
        'scope': 'target NIR Rust/C bindings compiled; not linked or executed in guest',
    }, indent=2) + '\n')

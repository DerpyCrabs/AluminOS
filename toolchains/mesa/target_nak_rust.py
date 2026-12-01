#!/usr/bin/env python3
"""Build the full no_std NAK Rust compiler for the selected native C ABI."""
import json
import hashlib
import re
from pathlib import Path
import subprocess
import tempfile

from check_nak import adapt_nak, prepare_nak
from target_bindings import meson_strings, rust_target
from target_nak_c import write_changed


def manifest(path, name, dependencies='', proc_macro=False, suffix=''):
    path.mkdir(exist_ok=True)
    write_changed(path / 'Cargo.toml', (f'''[package]
name = "{name}"
version = "0.0.0"
edition = "2021"
[lib]
path = "lib.rs"
''' + ('proc-macro = true\n' if proc_macro else '') + '[dependencies]\n' + dependencies + suffix).encode())


def generate_headers(source, out, env):
    out.mkdir(exist_ok=True)
    # Upstream generators overwrite outputs even when their bytes are unchanged.
    # Publish only the complete result, preserving Cargo's dependency mtimes.
    with tempfile.TemporaryDirectory(dir=out.parent) as temporary:
        generated = Path(temporary) / 'headers'
        _generate_headers(source, generated, env)
        for path in generated.iterdir():
            write_changed(out / path.name, path.read_bytes())


def _generate_headers(source, out, env):
    headers = source / 'src/nouveau/headers'
    out.mkdir(exist_ok=True)
    meson = (headers / 'meson.build').read_text()
    generated = []
    previous = {}
    for cls in meson_strings(meson, 'nv_classes'):
        original = headers / ('nvidia/classes/' + cls + '.h')
        for suffix, option, extra in [('', '--out-rs', []),
                ('_mthd', '--out-rs-mthd', ['--prev-in-h', str(previous[cls[-2:]])] if cls[-2:] in previous else [])]:
            dest = out / ('nvh_classes_' + cls + suffix + '.rs')
            subprocess.run(['python3', str(headers / 'class_parser.py'), '--in-h', str(original),
                            *extra, option, str(dest)], env=env, check=True)
            generated.append(dest)
        previous[cls[-2:]] = original
        for suffix in ('qmd', 'tex', 'sph'):
            header = headers / ('nvidia/classes/' + cls + suffix + '.h')
            if not header.exists(): continue
            dest = out / ('nvh_classes_' + cls + '_' + suffix + '.rs')
            subprocess.run(['python3', str(headers / 'struct_parser.py'), '--in-h', str(header),
                            '--out-rs', str(dest)], env=env, check=True)
            generated.append(dest)
    # NIL also consumes the PTE-kind constants from the public hardware headers.
    for family in meson_strings(meson, 'hwref_gens'):
        header = headers / 'nvidia/hwref' / family / 'dev_mmu.h'
        dest = out / ('nvh_hwref_' + Path(family).name + '_mmu.rs')
        subprocess.run([str(source.parent / 'target-host-tools/bin/bindgen'), str(header),
                        '--output', str(dest), '--use-core', '--allowlist-var', 'NV_MMU_.*'],
                       env=env, check=True)
        generated.append(dest)
    subprocess.run(['python3', str(headers / 'lib_rs_gen.py'), '--out-rs', str(out / 'lib.rs'),
                    *map(str, generated)], env=env, check=True)
    for path in generated:
        text = path.read_text().replace('std::ops::', 'core::ops::')
        for trait in ('Mthd', 'ArrayMthd'):
            declaration = f'use crate::{trait};\n'
            if not re.search(rf'\b{trait}\b', text.replace(declaration, '')):
                text = text.replace(declaration, '')
        path.write_text(text)
    (out / 'lib.rs').write_text('#![no_std]\n' + (out / 'lib.rs').read_text())


def run(work, env):
    source = work / 'target-source'
    out = work / 'target-nak-rust'
    prepare_nak(source / 'src/nouveau/compiler/nak', out)
    header_dir = out / 'nvidia_headers'
    generate_headers(source, header_dir, env)
    manifest(header_dir, 'nvidia_headers')
    util = out / 'mesa_util'
    manifest(util, 'mesa_util')
    for path in (source / 'src/util/rust').glob('*.rs'):
        text = adapt_nak(path.read_text(), 'mesa_util')
        if path.name == 'lib.rs': text = '#![no_std]\n' + text
        write_changed(util / path.name, text.encode())
    latency = out / 'nak_latencies'
    manifest(latency, 'nak_latencies')
    lat_src = source / 'src/nouveau/compiler/latencies'
    util = source / 'src/nouveau/headers'
    # Upstream's SM100 latency table is used by its SM120 scheduling model.
    csvs = meson_strings((lat_src / 'meson.build').read_text(), '_nak_lat_sm100_files')
    with tempfile.TemporaryDirectory(dir=out) as temporary:
        generated = Path(temporary)
        subprocess.run(['python3', str(lat_src / 'lat_rs_gen.py'), *[str(lat_src / 'sm100' / item) for item in csvs],
                        '-p', str(util), '--out-rs', str(generated / 'sm100.rs'), '--sm', 'sm100'], env=env, check=True)
        subprocess.run(['python3', str(lat_src / 'lib_rs_gen.py'), '-p', str(util),
                        '--out-rs', str(generated / 'lib.rs'), 'sm100'], env=env, check=True)
        write_changed(latency / 'sm100.rs', (generated / 'sm100.rs').read_bytes())
        write_changed(latency / 'lib.rs', b'#![no_std]\n' + (generated / 'lib.rs').read_bytes())
    hashes = out / 'rustc_hash'
    hashbrown = work / 'hashbrown-0.15.5'
    manifest(hashes, 'aluminos-rustc-hash', f'''hashbrown = {{ path = {str(hashbrown)!r}, default-features = false }}
rustc_hash_core = {{ package = "rustc-hash", version = "=2.1.1", default-features = false }}
''')
    write_changed(hashes / 'lib.rs', ('#![no_std]\npub use rustc_hash_core::*;\n'
        'pub type FxHashMap<K,V> = hashbrown::HashMap<K,V,FxBuildHasher>;\n'
        'pub type FxHashSet<K> = hashbrown::HashSet<K,FxBuildHasher>;\n').encode())
    proc_deps = '''syn = { version = "=2.0.87", features = ["full", "visit-mut"] }
quote = "=1.0.35"
proc-macro2 = "=1.0.86"
unicode-ident = "=1.0.12"
'''
    compiler_proc = out / 'compiler_proc'
    manifest(compiler_proc, 'compiler_proc', proc_deps)
    for path in (source / 'src/compiler/rust/proc').glob('*.rs'):
        if 'SPDX-License-Identifier: MIT' not in path.read_text(): raise ValueError('compiler proc license')
        write_changed(compiler_proc / path.name, path.read_text().replace('std::mem::', 'core::mem::').encode())
    ir_proc = out / 'nak_ir_proc'
    manifest(ir_proc, 'nak_ir_proc', proc_deps + f'compiler_proc = {{ path = {str(compiler_proc)!r} }}\n', proc_macro=True)
    write_changed(ir_proc / 'lib.rs', (source / 'src/nouveau/compiler/nak/ir_proc.rs').read_bytes())
    deps = f'''paste = "=1.0.14"
compiler = {{ package = "aluminos-mesa-compiler", path = {str(work / 'target-compiler-rust')!r} }}
nak_bindings = {{ package = "aluminos-nak-bindings", path = {str(work / 'target-nak-bindings')!r} }}
hashbrown = {{ path = {str(hashbrown)!r}, default-features = false }}
rustc_hash = {{ package = "aluminos-rustc-hash", path = "rustc_hash" }}
'''
    for name in ('mesa_util', 'nvidia_headers', 'nak_latencies', 'nak_ir_proc'):
        deps += f'{name} = {{ path = "{name}" }}\n'
    manifest(out, 'aluminos-nak', deps, suffix='\n[workspace]\n[profile.release]\nopt-level = 3\npanic = "unwind"\n')
    target = rust_target()
    command = ['cargo', 'build', '--manifest-path', str(out / 'Cargo.toml'), '--release',
               '--message-format=json-render-diagnostics', '-Zbuild-std=core,alloc',
               '-Zbuild-std-features=', '-Zjson-target-spec', '--target', str(target)]
    artifacts = []
    process = subprocess.Popen(command, env=dict(env, CARGO_TARGET_DIR=str(work / 'target-rust')),
                               stdout=subprocess.PIPE, text=True)
    with (out / 'build-events.jsonl').open('w') as events:
        for line in process.stdout:
            events.write(line)
            event = json.loads(line)
            if event.get('reason') == 'compiler-artifact' and event['target']['name'] == 'aluminos_nak':
                artifacts.extend(Path(path) for path in event['filenames'] if path.endswith('.rlib'))
            if event.get('reason') == 'compiler-message':
                print(event['message'].get('rendered', ''), end='', flush=True)
    if process.wait() != 0: raise RuntimeError('target NAK Cargo build failed')
    if len(artifacts) != 1: raise ValueError('expected exactly one native NAK rlib artifact')
    symbols = subprocess.check_output([str(Path(env['ALUMINOS_LLVM']) / 'llvm-nm'),
                                      '--defined-only', '--format=posix', str(artifacts[0])], env=env, text=True)
    defined = {parts[0] for line in symbols.splitlines()
               if len(parts := line.split()) >= 3 and parts[1] in ('T', 'W')}
    required = {'nak_compiler_create', 'nak_compile_shader', 'nak_fill_qmd'}
    if required - defined: raise ValueError('native NAK entry points missing')
    (out / 'defined-symbols.txt').write_text(symbols)
    (out / 'receipt.json').write_text(json.dumps({
        'artifact': str(artifacts[0]), 'sha256': hashlib.sha256(artifacts[0].read_bytes()).hexdigest(),
        'required_symbols': sorted(required),
        'scope': 'target compiler library; not linked or executed in the guest',
    }, indent=2) + '\n')
    print('Native NAK Rust compiler built for the AluminOS target ABI.', flush=True)

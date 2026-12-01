#!/usr/bin/env python3
"""Native NAK ABI declarations, excluding Nouveau's Linux hardware-test API."""
import json
from pathlib import Path
import subprocess

from target_bindings import binding_c_args, meson_strings, rust_target, target_command
from generated import generate_files, write_changed


def run(work, env):
    source = work / 'target-source'
    build = work / 'target-build'
    out = work / 'target-nak-bindings'
    out.mkdir(exist_ok=True)
    bindgen = work / 'target-host-tools/bin/bindgen'
    entries = json.loads((build / 'compile_commands.json').read_text())
    entry = next(item for item in entries if item['file'].endswith('/nir.c'))
    arguments = binding_c_args(target_command(entry, out / 'unused.o', out / 'unused.c'))
    arguments += ['-I' + str(source / 'src/nouveau/headers')]
    compiler_meson = (source / 'src/compiler/rust/meson.build').read_text()
    options = []
    for name in meson_strings(compiler_meson, '_compiler_binding_types'):
        options += ['--blocklist-type', name]
    # bindgen 0.72.1 emits transmute for C boolean bitfield values. Its
    # generated ABI definitions are also consumed by native/bindings.
    generate_files([str(bindgen), str(source / 'src/nouveau/compiler/nak_private.h'),
                    '--output', str(out / 'lib.rs'), '--use-core', '--wrap-unsafe-ops',
                    '--raw-line', '#![no_std]',
                    '--raw-line', '#![allow(non_camel_case_types, non_snake_case, non_upper_case_globals, unused_unsafe, improper_ctypes, unnecessary_transmutes)]',
                    '--raw-line', 'use compiler::bindings::*;',
                    '--allowlist-type', 'nak_.*', '--allowlist-var', 'NAK_.*',
                    '--allowlist-function', 'nak_.*', '--blocklist-type', 'glsl_.*',
                    '--blocklist-type', 'pipe_format.*', '--no-prepend-enum-name',
                    '--with-derive-default', '--rust-target', 'nightly', '--rust-edition', '2021',
                    *options, '--', *arguments], [out / 'lib.rs'], cwd=entry['directory'],
                   env=env)
    # The native binding header contains only compiler/device-layout declarations.
    text = (out / 'lib.rs').read_text()
    if 'nouveau_ws_' in text or 'pub fn drm' in text or 'DRM_IOCTL' in text:
        raise ValueError('Linux winsys leaked into native compiler bindings')
    compiler = work / 'target-compiler-rust'
    write_changed(out / 'Cargo.toml', f'''[workspace]
[package]
name = "aluminos-nak-bindings"
version = "0.0.0"
edition = "2021"
[lib]
name = "nak_bindings"
path = "lib.rs"
[dependencies]
compiler = {{ package = "aluminos-mesa-compiler", path = {str(compiler)!r} }}
[profile.release]
opt-level = 3
panic = "unwind"
'''.encode())
    target = rust_target()
    subprocess.run(['cargo', 'build', '--manifest-path', str(out / 'Cargo.toml'), '--release',
                    '-Zbuild-std=core,alloc', '-Zbuild-std-features=', '-Zjson-target-spec',
                    '--target', str(target)], env=dict(env, CARGO_TARGET_DIR=str(work / 'target-rust')), check=True)
    print('Native NAK bindings: target ABI compiled without Nouveau winsys/DRM declarations.', flush=True)

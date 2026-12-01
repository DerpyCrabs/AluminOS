#!/usr/bin/env python3
"""Compile NAK's Rust code without std, verifying with host-only C bindings.

The required native logger and unwind hooks must be supplied by the guest.
Host hook implementations are only linked to the test executable.
"""
import argparse
from pathlib import Path
import re
import shlex
import shutil
import subprocess
from generated import write_changed


def adapt_nak(source, name):
    if 'SPDX-License-Identifier: MIT' not in source:
        raise ValueError('expected MIT NAK source')
    if name == 'ir':
        for model in ('20', '32', '50'):
            source = source.replace(f'use crate::sm{model}::ShaderModel{model};\n', '')
        start = source.index('        } else if $self.sm >= 50 {')
        end = source.index('        } else {', start)
        source = source[:start] + source[end:]
    if name == 'api':
        source = source.replace('    let dev = unsafe { &*dev };',
                                '    let dev = unsafe { &*dev };\n    if dev.sm < 75 { return core::ptr::null_mut(); }', 1)
        source = source.replace('use std::env;\n', '').replace('use std::sync::OnceLock;\n', '')
        source = source.replace('use std::panic;', 'use crate::runtime::panic;')
        start = source.index('pub struct Debug {')
        end = source.index('pub trait GetDebugFlags', start)
        source = source[:start] + source[end:]
        start = source.index('pub static DEBUG:')
        end = source.index('#[unsafe(no_mangle)]', start)
        source = source[:start] + '''pub static DEBUG: crate::runtime::DebugFlags = crate::runtime::DebugFlags::new();
impl GetDebugFlags for crate::runtime::DebugFlags {
    fn debug_flags(&self) -> u32 { self.get() }
}
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_nak_configure_debug(flags: u32) -> bool { DEBUG.configure(flags) }

''' + source[end:]
    if name == 'opt_instr_sched_common':
        # Explicit caller-owned diagnostic sink, rather than a hardcoded /tmp file.
        source = source.replace('    g: &DepGraph,\n) -> std::io::Result<()> {',
                                '    g: &DepGraph,\n    w: &mut impl core::fmt::Write,\n) -> core::fmt::Result {')
        start = source.index('    // dot /tmp/')
        end = source.index('    writeln!(w, "digraph', start)
        source = source[:start] + source[end:]
        source = source.replace('    w.flush()?;\n', '')
    source = source.replace('std::ffi::{CStr, CString}', 'core::ffi::CStr;\nuse alloc::ffi::CString')
    source = source.replace('std::os::raw::', 'core::ffi::')
    source = source.replace('std::collections::hash_map::Entry', 'hashbrown::hash_map::Entry')
    source = source.replace('std::collections::HashMap', 'hashbrown::HashMap')
    for item in ('BTreeSet', 'BinaryHeap', 'VecDeque'):
        source = source.replace('std::collections::' + item, 'alloc::collections::' + item)
    for item in ('array', 'cell', 'cmp', 'fmt', 'hash', 'iter', 'marker', 'mem', 'num', 'ops', 'ptr', 'slice', 'str'):
        source = re.sub(r'\bstd::' + item + r'\b', 'core::' + item, source)
    source = source.replace('std::vec::', 'alloc::vec::')
    source = source.replace('use core::hash::RandomState;', 'use std::hash::RandomState;')  # upstream tests only
    # Runtime tests remain cfg(test), validated separately from the production rlib.
    source = source.replace('eprintln!', 'mesa_log!').replace('eprint!', 'mesa_print!')
    source = source.replace('10_f32.powf((loop_depth + 1.0).log2()) as u64', 'crate::runtime::loop_weight(loop_depth)')
    for module in ('graph', 'net_live'):
        source = source.replace('mod ' + module + ' {', 'mod ' + module + ' {\n    use alloc::vec::Vec;')
    return source + '\n'


def prepare_nak(source, out):
    out.mkdir(exist_ok=True)
    here = Path(__file__).resolve().parent
    prelude = '#[allow(unused_imports)] use alloc::{boxed::Box, string::{String, ToString}, vec::Vec};\n'
    for path in source.glob('*.rs'):
        if path.stem in ('hw_runner', 'hw_tests', 'nvdisasm_tests', 'ir_proc', 'sm20', 'sm32', 'sm50', 'sm30_instr_latencies'): continue
        adapted = adapt_nak(path.read_text(), path.stem)
        if path.stem == 'lib':
            for name in ('hw_runner', 'hw_tests', 'nvdisasm_tests'):
                adapted = adapted.replace('#[cfg(test)]\nmod ' + name + ';', '')
            for name in ('sm20', 'sm32', 'sm50', 'sm30_instr_latencies'):
                adapted = adapted.replace('mod ' + name + ';', '')
            adapted = ('#![no_std]\n#[macro_use] extern crate alloc;\n#[cfg(test)] extern crate std;\n'
                'macro_rules! mesa_log { () => { crate::runtime::log(format_args!("")) }; ($($arg:tt)*) => { crate::runtime::log(format_args!($($arg)*)) }; }\n'
                'macro_rules! mesa_print { ($($arg:tt)*) => { crate::runtime::print(format_args!($($arg)*), false) }; }\n'
                'mod runtime;\n#[cfg(test)] mod runtime_host;\n#[cfg(test)] mod runtime_tests;\n' + adapted)
        # These upstream modules also serve the pre-SM75 backends omitted above.
        # Keep the shared IR/legalizer definitions intact when building our subset.
        if path.stem in ('ir', 'legalize'):
            adapted = '#![allow(dead_code)]\n' + adapted
        if path.stem in ('ir', 'from_nir', 'qmd'):
            # Preserve Mesa's F/I/U constructors and size_B unit convention.
            adapted = '#![allow(non_snake_case)]\n' + adapted
        if path.stem != 'lib':
            lines = adapted.splitlines(keepends=True)
            index = max((i + 1 for i, line in enumerate(lines) if line.startswith('#![')), default=0)
            lines.insert(index, prelude)
            adapted = ''.join(lines)
        write_changed(out / path.name, adapted.encode())
    for dest, original in [('runtime', 'nak_runtime'), ('runtime_host', 'nak_runtime_host'),
                           ('runtime_tests', 'nak_runtime_tests'), ('compile_guard', 'compile_guard')]:
        write_changed(out / (dest + '.rs'), (here / (original + '.rs')).read_bytes())


def run(work, export_store=False):
    here = Path(__file__).resolve().parent
    source = work / 'host-source/src/nouveau/compiler/nak'
    build = work / 'nak-host-build'
    out = work / 'nak-no-std-host'
    out.mkdir(exist_ok=True)
    prepare_nak(source, out)
    commands = subprocess.check_output(['ninja', '-C', str(build), '-t', 'commands',
                                        'src/nouveau/compiler/nak'], text=True)
    # Proc macros run on the host, but their emitted expressions must use core.
    proc_source = out / 'compiler-proc'
    proc_source.mkdir(exist_ok=True)
    for path in (work / 'host-source/src/compiler/rust/proc').glob('*.rs'):
        text = path.read_text()
        if 'SPDX-License-Identifier: MIT' not in text: raise ValueError('compiler proc license')
        (proc_source / path.name).write_text(text.replace('std::mem::', 'core::mem::'))
    def rebuild_macro(name, source_file, destination, replacement=None):
        command = next(shlex.split(line) for line in commands.splitlines()
                       if '--crate-name ' + name + ' ' in line)
        command[-1] = str(source_file)
        while '--emit' in command:
            index = command.index('--emit')
            del command[index:index+2]
        if replacement:
            command = [replacement if arg.startswith('compiler_proc=') else arg for arg in command]
        command += ['-o', str(destination)]
        subprocess.run(command, cwd=build, check=True)
    compiler_proc = out / 'libcompiler_proc.rlib'
    rebuild_macro('compiler_proc', proc_source / 'lib.rs', compiler_proc)
    ir_proc = out / 'libnak_ir_proc.so'
    rebuild_macro('nak_ir_proc', source / 'ir_proc.rs', ir_proc, 'compiler_proc=' + str(compiler_proc))
    # Reuse exact upstream dependency paths, replacing all runtime Rust libraries below.
    original = shlex.split(commands.splitlines()[-1])
    dependencies = {}
    for index, arg in enumerate(original):
        if arg == '--extern':
            name, path = original[index+1].split('=', 1)
            dependencies[name] = str(build / path) if not Path(path).is_absolute() else path
    dependencies['nak_ir_proc'] = str(ir_proc)
    dependencies.pop('nv_push_rs', None)
    dependencies.pop('acorn', None)
    dependencies['compiler'] = str(work / 'compiler-no-std-host/libcompiler.rlib')
    dependencies['hashbrown'] = str(work / 'rust-core/host/libhashbrown.rlib')
    # Other dependency substitutions are explicit; do not accidentally link host std rlibs.
    def rust_library(name, source_file, extra=()):
        dest = out / ('lib' + name + '.rlib')
        subprocess.run(['rustc', '--edition=2021', '--crate-name=' + name, '--crate-type=rlib',
                        str(source_file), '-O', '-o', str(dest), *extra], check=True)
        dependencies[name] = str(dest)
    util = out / 'mesa_util'
    util.mkdir(exist_ok=True)
    for path in (work / 'host-source/src/util/rust').glob('*.rs'):
        text = adapt_nak(path.read_text(), 'mesa_util')
        (util / path.name).write_text(('#![no_std]\n' if path.name == 'lib.rs' else '') + text)
    rust_library('mesa_util', util / 'lib.rs')
    latencies = build / 'src/nouveau/compiler/latencies'
    lat_out = out / 'latencies'
    lat_out.mkdir(exist_ok=True)
    for path in latencies.glob('*.rs'):
        (lat_out / path.name).write_text(('#![no_std]\n' if path.name == 'lib.rs' else '') + adapt_nak(path.read_text(), 'latencies'))
    rust_library('nak_latencies', lat_out / 'lib.rs')
    headers = out / 'headers'
    headers.mkdir(exist_ok=True)
    for path in (build / 'src/nouveau/headers').glob('*.rs'):
        text = path.read_text().replace('std::ops::', 'core::ops::')
        (headers / path.name).write_text(('#![no_std]\n' if path.name == 'lib.rs' else '') + text)
    rust_library('nvidia_headers', headers / 'lib.rs')
    command = next(shlex.split(line) for line in commands.splitlines()
                   if shlex.split(line)[0].endswith('/bindgen')
                   and shlex.split(line)[shlex.split(line).index('--output')+1].endswith('/nak_bindings.rs'))
    command.insert(1, '--use-core')
    destination = out / 'nak_bindings.rs'
    command[command.index('--output')+1] = str(destination)
    subprocess.run(command, cwd=build, check=True)
    destination.write_text('#![no_std]\n' + destination.read_text())
    extra = ['--extern', 'compiler=' + dependencies['compiler'], '-Ldependency=' + str(work / 'rust-core/host')]
    rust_library('nak_bindings', destination, extra)
    # Use the unchanged no_std hasher; native collection aliases belong to our wrapper.
    path = work / 'host-source/subprojects/rustc-hash-2.1.1/src/lib.rs'
    rust_library('rustc_hash_core', path)
    (out / 'rustc_hash.rs').write_text('#![no_std]\npub use rustc_hash_core::*;\n'
        'pub type FxHashMap<K,V> = hashbrown::HashMap<K,V,FxBuildHasher>;\n'
        'pub type FxHashSet<K> = hashbrown::HashSet<K,FxBuildHasher>;\n')
    rust_library('rustc_hash', out / 'rustc_hash.rs', ['--extern', 'hashbrown=' + dependencies['hashbrown'],
                  '--extern', 'rustc_hash_core=' + dependencies['rustc_hash_core']])
    common = ['rustc', '--edition=2021', '--crate-name=nak_rs', str(out / 'lib.rs'), '-O',
              '-Ldependency=' + str(out), '-Ldependency=' + str(work / 'rust-core/host')]
    for name, path in dependencies.items(): common += ['--extern', name + '=' + path]
    subprocess.run([*common, '--crate-type=rlib', '-o', str(out / 'libnak_rs.rlib')], cwd=build, check=True)
    import json
    from target_bindings import target_command
    entries = json.loads((build / 'compile_commands.json').read_text())
    entry = next(item for item in entries if item['file'].endswith('/nak_nir.c'))
    from compiler_layout import generate
    layout = out / 'compiler_layout.c'
    layout.write_text(generate(work / 'host-source'))
    subprocess.run(target_command(entry, out / 'compiler_layout.o', layout),
                   cwd=entry['directory'], check=True)
    fixture = out / 'compute_store.o'
    subprocess.run(target_command(entry, fixture, here / 'fixtures/compute_store.c'),
                   cwd=entry['directory'], check=True)
    subprocess.run(['ninja', '-C', str(build), 'src/compiler/nir/libnir.a', 'src/nouveau/compiler/libnak.a'], check=True)
    links = ['-Clink-arg=src/compiler/nir/libnir.a', '-Clink-arg=src/nouveau/compiler/libnak.a']
    links += [arg for arg in original if arg.startswith(('-Clink-arg=', '-L'))]
    test = out / 'nak-tests'
    subprocess.run([*common, '--test', *links, '-Clink-arg=' + str(work / 'compiler-no-std-host/errno.o'),
                    '-Clink-arg=' + str(fixture), '-Clink-arg=' + str(out / 'compiler_layout.o'), '-o', str(test)], cwd=build, check=True)
    subprocess.run([str(test)], check=True)
    if export_store:
        exporter = out / 'export-store'
        export_command = [*common, '-Ldependency=' + str(work / 'compiler-no-std-host')]
        export_command[export_command.index('--crate-name=nak_rs')] = '--crate-name=nak_export'
        export_command[export_command.index(str(out / 'lib.rs'))] = str(here / 'export_store.rs')
        subprocess.run([*export_command, '--extern', 'nak_rs=' + str(out / 'libnak_rs.rlib'),
                        *links, '-Clink-arg=' + str(work / 'compiler-no-std-host/errno.o'),
                        '-Clink-arg=' + str(fixture), '-Clink-arg=' + str(out / 'compiler_layout.o'),
                        '-o', str(exporter)], cwd=build, check=True)
        generated = out / 'compute-image.bin'
        subprocess.run([str(exporter), str(generated)], check=True)
        if generated.read_bytes() != (here / 'fixtures/sm86-compute.bin').read_bytes():
            raise ValueError('NAK exporter disagrees with the SM86 compute qualification fixture')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--work', type=Path, required=True)
    parser.add_argument('--export-store', action='store_true')
    args = parser.parse_args()
    run(args.work.resolve(), args.export_store)

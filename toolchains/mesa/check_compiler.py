#!/usr/bin/env python3
"""Exercise the complete no_std Rust NIR wrapper with host C bindings.

This validates Rust runtime independence, not the AluminOS C ABI: target
bindings and target C libraries must be generated separately before linking.
"""
import argparse
from pathlib import Path
import shlex
import shutil
import subprocess

from check_rust import adapt


def adapt_compiler(source):
    source = source.replace('use std::io;', 'use crate::io;')
    source = source.replace('std::ffi::CString', 'alloc::ffi::CString')
    source = source.replace('io::Error::new(io::ErrorKind::InvalidInput, "offset too large")',
                            'io::Error::InvalidInput("offset too large")')
    for module in ('ffi', 'pin', 'str'):
        source = source.replace('std::' + module + '::', 'core::' + module + '::')
    source = source.replace('use std::str;', 'use core::str;')
    return adapt(source).replace('use alloc::{boxed::Box, vec::Vec};',
                                 'use alloc::{boxed::Box, string::String, vec::Vec};')


def run(work):
    source = work / 'host-source/src/compiler/rust'
    build = work / 'nak-host-build'
    out = work / 'compiler-no-std-host'
    out.mkdir(exist_ok=True)
    here = Path(__file__).resolve().parent
    modules = [line.removeprefix('pub mod ').removesuffix(';')
               for line in (source / 'lib.rs').read_text().splitlines()
               if line.startswith('pub mod ') and line != 'pub mod bindings;']
    for module in modules:
        (out / (module + '.rs')).write_text(adapt_compiler((source / (module + '.rs')).read_text()))
    commands = subprocess.check_output(['ninja', '-C', str(build), '-t', 'commands',
                                        'src/compiler/rust/compiler_test'], text=True)
    # Regenerate with bindgen's core mode; retain its ABI layout assertions.
    binding_command = next(shlex.split(line) for line in commands.splitlines()
                           if shlex.split(line)[0].endswith('/bindgen')
                           and 'bindings.h' in shlex.split(line)[1])
    binding_command.insert(1, '--use-core')
    for option, path in [('--output', out / 'bindings.rs'),
                         ('--wrap-static-fns-path', out / 'bindings.c'),
                         ('-MF', out / 'bindings.d')]:
        binding_command[binding_command.index(option) + 1] = str(path)
    subprocess.run(binding_command, cwd=build, check=True)
    shutil.copyfile(here / 'native_io.rs', out / 'io.rs')
    shutil.copyfile(here / 'stream_tests.rs', out / 'stream_tests.rs')
    (out / 'lib.rs').write_text('#![no_std]\n#[macro_use] extern crate alloc;\n'
        '#[cfg(test)] extern crate std;\n'
        '#[allow(non_camel_case_types, non_snake_case, non_upper_case_globals)] pub mod bindings;\n'
        'pub mod io;\n' + '\n'.join(f'pub mod {module};' for module in modules)
        + '\n#[cfg(test)] mod stream_tests;\n')
    for name, path in [('errno', here / 'native_errno.c'),
                       ('test_errno', here / 'fixtures/stream_errno.c')]:
        subprocess.run(['cc', '-c', str(path), '-o', str(out / (name + '.o'))], check=True)
    # Reuse the actual Mesa host test's static C dependency closure.
    original = shlex.split(commands.splitlines()[-1])
    links = [arg for arg in original if arg.startswith(('-Clink-arg=', '-L'))]
    hashbrown = work / 'rust-core/host/libhashbrown.rlib'
    common = ['rustc', '--edition=2021', '--crate-name=compiler', str(out / 'lib.rs'),
              '--extern', 'hashbrown=' + str(hashbrown)]
    # Compile production without test std, then execute upstream behavior tests.
    subprocess.run([*common, '--crate-type=rlib', '-O', '-o', str(out / 'libcompiler.rlib')], check=True)
    test = out / 'compiler-tests'
    subprocess.run([*common, '--test', '-O', *links,
                    '-Clink-arg=' + str(out / 'errno.o'),
                    '-Clink-arg=' + str(out / 'test_errno.o'), '-o', str(test)], cwd=build, check=True)
    subprocess.run([str(test)], check=True)
    print('Full Rust NIR compiler wrapper: no_std host library and stream tests passed.', flush=True)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--work', type=Path, required=True)
    run(parser.parse_args().work.resolve())

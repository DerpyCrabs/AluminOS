#!/usr/bin/env python3
"""Focused x86 linker contract fixture; does not execute a C++ runtime."""
import os
import pathlib
import subprocess
import struct
import sys
import tempfile

script = pathlib.Path(sys.argv[1]).resolve()
validator = script.parents[2] / 'scripts/test-kernel-layout.py'
linker = os.environ.get('CXX_LAYOUT_LD', 'ld.lld').split()
source = r'''
.section .requests,"aw"
.quad 0
.section .rodata,"a"
.quad 0x5678
.section .text,"ax"
.global _start
_start: call fixture_ifunc
ret
fixture_resolver: lea fixture_body(%rip), %rax
ret
fixture_body: ret
.type fixture_ifunc,@gnu_indirect_function
.set fixture_ifunc,fixture_resolver
.section __lcxx_override,"ax"
.global fixture_override
fixture_override: ret
.section .preinit_array,"aw",@preinit_array
.quad fixture_body
.section .init_array.51,"aw",@init_array
.quad 51
.section .init_array.50,"aw",@init_array
.quad 50
.section .init_array,"aw",@init_array
.quad 99
.section .fini_array,"aw",@fini_array
.quad 88
.section .tdata,"awT",@progbits
.balign 32
.quad 0x1234
.section .tbss,"awT",@nobits
.balign 64
.space 80
.section .bss,"aw",@nobits
.global ordinary_bss
ordinary_bss: .space 32
'''
with tempfile.TemporaryDirectory() as temp:
    root = pathlib.Path(temp)
    (root / 'fixture.s').write_text(source)
    subprocess.run(['clang', '--target=x86_64-none-elf', '-c', str(root / 'fixture.s'), '-o', str(root / 'fixture.o')], check=True)
    subprocess.run(linker + ['-T', str(script), str(root / 'fixture.o'), '-o', str(root / 'fixture.elf')], check=True)
    subprocess.run([sys.executable, str(validator), str(root / 'fixture.elf')], check=True)
    symbols = subprocess.check_output(['llvm-nm', '--defined-only', str(root / 'fixture.elf')], text=True)
    names = {line.split()[2]: int(line.split()[0], 16) for line in symbols.splitlines() if len(line.split()) == 3}
    for name in ['__preinit_array_start', '__preinit_array_end', '__init_array_start', '__init_array_end', '__fini_array_start', '__fini_array_end', '__tls_start', '__tls_file_end', '__tls_end', '__dso_handle']:
        assert name in names, name
    assert names['__preinit_array_end'] - names['__preinit_array_start'] == 8
    assert names['__init_array_end'] - names['__init_array_start'] == 24
    assert names['__fini_array_end'] - names['__fini_array_start'] == 8
    assert names['__rodata_start'] <= names['__init_array_start'] < names['__fini_array_end'] <= names['__rodata_end']
    assert names['__data_start'] <= names['__tls_start'] < names['__tls_file_end'] <= names['__tls_end'] <= names['ordinary_bss'] < names['__data_end']
    assert names['__tls_start'] % 64 == 0
    assert names['__text_start'] <= names['fixture_override'] < names['__text_end']
    assert names['__text_end'] % 4096 == 0 and names['__rodata_start'] % 4096 == 0
    assert names['__rodata_start'] <= names['__rela_start'] < names['__rela_end'] <= names['__rodata_end']
    elf = (root / 'fixture.elf').read_bytes()
    shoff = struct.unpack_from('<Q', elf, 40)[0]
    stride, count = struct.unpack_from('<HH', elf, 58)
    rela_sizes = [struct.unpack_from('<Q', elf, shoff+i*stride+32)[0] for i in range(count)
                  if struct.unpack_from('<I', elf, shoff+i*stride+4)[0] == 4]
    assert rela_sizes == [names['__rela_end'] - names['__rela_start']] == [24], rela_sizes
    headers = subprocess.check_output(['llvm-readelf', '-lW', str(root / 'fixture.elf')], text=True)
    relocations = subprocess.run(['llvm-readelf', '-rW', str(root / 'fixture.elf')], text=True, capture_output=True, check=True)
    assert not relocations.stderr, relocations.stderr
    assert 'R_X86_64_IRELATIVE' in relocations.stdout
    tls = next(line.split() for line in headers.splitlines() if line.strip().startswith('TLS '))
    assert int(tls[5], 16) > int(tls[4], 16) > 0
    assert int(tls[-1], 16) == 64
    subprocess.run(['llvm-objcopy', '--dump-section', '.init_array=' + str(root / 'init-array'), str(root / 'fixture.elf')], check=True)
    data = (root / 'init-array').read_bytes()
    assert list(struct.unpack('<QQQ', data)) == [50, 51, 99]
    # Negative controls alter only section metadata of a valid image. None may
    # use the lifecycle exception to admit arbitrary writable or executable data.
    string_index = struct.unpack_from('<H', elf, 62)[0]
    string_offset, string_size = struct.unpack_from('<QQ', elf, shoff + string_index * stride + 24)
    strings = elf[string_offset:string_offset + string_size]
    sections = {}
    for i in range(count):
        header = shoff + i * stride
        name_offset = struct.unpack_from('<I', elf, header)[0]
        name = strings[name_offset:strings.index(b'\0', name_offset)].decode()
        sections[name] = header
    for label, section, field, fmt, value in [
        ('writable-rodata', '.rodata', 8, '<Q', 3),
        ('executable-callback', '.init_array', 8, '<Q', 7),
        ('wrong-type', '.init_array', 4, '<I', 1),
        ('wrong-bounds', '.init_array', 32, '<Q', 16),
        ('writable-orphan', '.init_array', 0, '<I', struct.unpack_from('<I', elf, sections['.text'])[0]),
    ]:
        invalid = bytearray(elf)
        struct.pack_into(fmt, invalid, sections[section] + field, value)
        path = root / (label + '.elf')
        path.write_bytes(invalid)
        result = subprocess.run([sys.executable, str(validator), str(path)], capture_output=True, text=True)
        assert result.returncode != 0, label
        print(label + ': rejected')
    # The current genuine entry has only TBSS. Keep that distinct from the
    # initialized-template case above and from kernels without any C++ TLS.
    for name, body in [('zero', source.replace('.section .tdata,"awT",@progbits\n.balign 32\n.quad 0x1234\n', '')),
                       ('empty', '.section .requests,"aw"\n.quad 0\n.section .text,"ax"\n.global _start\n_start: ret\n')]:
        (root / 'variant.s').write_text(body)
        subprocess.run(['clang', '--target=x86_64-none-elf', '-c', str(root / 'variant.s'), '-o', str(root / 'variant.o')], check=True)
        subprocess.run(linker + ['-T', str(script), str(root / 'variant.o'), '-o', str(root / 'variant.elf')], check=True)
        subprocess.run([sys.executable, str(validator), str(root / 'variant.elf')], check=True)
        syms = subprocess.check_output(['llvm-nm', '--defined-only', str(root / 'variant.elf')], text=True)
        values = {line.split()[2]: int(line.split()[0], 16) for line in syms.splitlines() if len(line.split()) == 3}
        assert values['__tls_file_end'] == values['__tls_start']
        if name == 'zero':
            assert values['__tls_end'] - values['__tls_start'] == 80
            assert values['ordinary_bss'] >= values['__tls_end']
            ph = subprocess.check_output(['llvm-readelf', '-lW', str(root / 'variant.elf')], text=True)
            entry = next(line.split() for line in ph.splitlines() if line.strip().startswith('TLS '))
            assert int(entry[4], 16) == 0 and int(entry[5], 16) == 80
        else:
            assert values['__tls_end'] == values['__tls_start']
print('C++ linker lifecycle/TLS fixture PASS')

#!/usr/bin/env python3
"""Build Mesa's hardware description against an explicit native-owner snapshot."""
import json
import shlex
import subprocess
from pathlib import Path
from target_bindings import target_command
from target_nak_c import write_changed, ninja_path


def replace_once(text, old, new):
    if text.count(old) != 1:
        raise ValueError('pinned Intel device source changed: ' + old[:80])
    return text.replace(old, new)


def remove_span(text, start, end):
    if text.count(start) != 1 or text.count(end) != 1:
        raise ValueError('pinned Intel device source boundaries changed')
    first, last = text.index(start), text.index(end)
    if first >= last:
        raise ValueError('reversed Intel device source boundaries')
    return text[:first] + text[last:]


def adapt_device(text):
    for name in ('util/libdrm.h', 'i915/intel_device_info.h', 'xe/intel_device_info.h',
                 'virtio/intel_virtio.h', 'common/intel_gem.h'):
        text = replace_once(text, '#include "' + name + '"\n', '')
    # Default PCI topology is not authority: only the owner snapshot fills masks.
    text = remove_span(text, '/* Generate mask from the device data. */',
                       'void\nintel_device_info_update_cs_workgroup_threads(')
    text = replace_once(text, '   fill_masks(devinfo);\n', '')
    text = remove_span(text, 'static bool\nintel_get_device_info_from_pci_id_common(',
                       'bool\nintel_device_info_compute_system_memory(')
    text = remove_span(text, 'bool\nintel_get_device_info_from_fd(',
                       'enum intel_wa_steppings\nintel_device_info_wa_stepping(')
    return text + '\n#include "intel_native_device.c"\n'


def adapt_hwconfig(text):
    for name in ('intel/common/intel_gem.h', 'i915/intel_device_info.h', 'xe/intel_device_info.h'):
        text = replace_once(text, '#include "' + name + '"\n', '')
    marker = 'static void\nprint_hwconfig_item('
    if text.count(marker) != 1:
        raise ValueError('pinned HWCONFIG source changed')
    return text[:text.index(marker)]


def run(work, sdk, env):
    source, build = work / 'target-source', work / 'target-build'
    out = work / 'target-intel-device'
    dev = out / 'dev'
    dev.mkdir(parents=True, exist_ok=True)
    # Both Mesa include spellings must name the same files: intel_kmd.h uses
    # pragma once, so copying a second header would duplicate its enum.
    (out / 'intel').mkdir(exist_ok=True)
    alias = out / 'intel/dev'
    if not alias.is_symlink():
        alias.symlink_to('../dev', target_is_directory=True)
    upstream = source / 'src/intel/dev'
    here = Path(__file__).resolve().parent
    for name in ('intel_device_info.h', 'intel_hwconfig.h', 'intel_hwconfig_types.h', 'intel_debug.h'):
        write_changed(dev / name, (upstream / name).read_bytes())
    kmd = replace_once((upstream / 'intel_kmd.h').read_text(), '   INTEL_KMD_TYPE_LAST',
                       '   INTEL_KMD_TYPE_ALUMINOS,\n   INTEL_KMD_TYPE_LAST')
    write_changed(dev / 'intel_kmd.h', kmd.encode())
    write_changed(dev / 'intel_device_info.c', adapt_device((upstream / 'intel_device_info.c').read_text()).encode())
    write_changed(dev / 'intel_hwconfig.c', adapt_hwconfig((upstream / 'intel_hwconfig.c').read_text()).encode())
    for name in ('intel_native_device.h', 'intel_native_device.c'):
        write_changed(dev / name, (here / name).read_bytes())
    commands = json.loads((build / 'compile_commands.json').read_text())
    entry = next(c for c in commands if c['file'].endswith('/intel_device_info.c') and '/i915/' not in c['file'] and '/xe/' not in c['file'])
    sources = [dev / 'intel_device_info.c', dev / 'intel_hwconfig.c',
               upstream / 'intel_debug.c', build / 'src/intel/dev/intel_wa.c']
    ninja = ['rule cc', '  command = $command', '  depfile = $out.d', '  deps = gcc',
             'rule archive', '  command = ' + shlex.quote(str(sdk / 'host/usr/lib/llvm-19/bin/llvm-ar')) + ' rcs $out $in']
    objects = []
    for path in sources:
        obj = out / (path.stem + '.o')
        command = target_command(entry, obj, path)
        command[1:1] = ['-I' + str(dev), '-I' + str(out)]
        command += ['-MD', '-MF', str(obj) + '.d', '-MT', str(obj)]
        ninja += ['build ' + ninja_path(obj) + ': cc ' + ninja_path(path),
                  '  command = ' + shlex.join(command).replace('$', '$$')]
        objects.append(obj)
    archive = out / 'libintel_native_device.a'
    ninja += ['build ' + ninja_path(archive) + ': archive ' + ' '.join(ninja_path(p) for p in objects)]
    write_changed(out / 'build.ninja', ('\n'.join(ninja) + '\n').encode())
    subprocess.run(['ninja', '-f', str(out / 'build.ninja'), '-j4', str(archive)],
                   cwd=entry['directory'], env=env, check=True)

    undefined = subprocess.check_output([str(sdk / 'host/usr/lib/llvm-19/bin/llvm-nm'),
                                         '--undefined-only', '--format=posix', str(archive)],
                                        env=env, text=True)
    for line in undefined.splitlines():
        parts = line.split()
        if len(parts) >= 2 and parts[1] in ('U', 'w') and parts[0].startswith(
                ('drm', 'intel_ioctl', 'intel_get_kmd_type', 'intel_device_info_i915_',
                 'intel_device_info_xe_', 'intel_virtio_')):
            raise ValueError('Linux device-query dependency: ' + parts[0])
    write_changed(out / 'undefined-symbols.txt', undefined.encode())

    # Execute the same adapter with Mesa's host utility library. This checks
    # metadata transformation, not GPU execution or the freestanding ABI.
    host_build = work / 'host-build'
    subprocess.run(['ninja', '-C', str(host_build), '-j4', 'src/util/libxmlconfig.a'], env=env, check=True)
    host_commands = json.loads((host_build / 'compile_commands.json').read_text())
    host_entry = next(c for c in host_commands if c['file'].endswith('/nir.c'))
    host_objects = []
    for path in [*sources, here / 'fixtures/intel_native_device.c']:
        obj = out / ('host-' + path.stem + '.o')
        # Fixture and adapter have different basenames only by directory.
        if path.parent.name == 'fixtures':
            obj = out / 'host-fixture.o'
        command = target_command(host_entry, obj, path)
        command[1:1] = ['-I' + str(dev), '-I' + str(out),
                        '-I' + str(build / 'src/intel/dev'), '-I' + str(build / 'src'),
                        '-I' + str(build / 'src/intel'),
                        '-I' + str(source / 'src/intel'),
                        '-I' + str(source / 'src'), '-I' + str(source / 'include')]
        command += ['-UNDEBUG', '-ffunction-sections', '-fdata-sections']
        subprocess.run(command, cwd=host_entry['directory'], env=env, check=True)
        host_objects.append(obj)
    test = out / 'host-device-test'
    subprocess.run(['cc', '-o', str(test), *map(str, host_objects),
                    '-Wl,--gc-sections', str(host_build / 'src/util/libxmlconfig.a'),
                    str(host_build / 'src/util/libmesa_util.a'),
                    str(host_build / 'src/util/blake3/libblake3.a'),
                    '-lm', '-pthread', '-ldl', '-lz', '-lzstd', '-lexpat'], env=env, check=True)
    subprocess.run([str(test)], env=env, check=True, timeout=10)
    write_changed(out / 'host-test-result.json',
                  (json.dumps({'passed': True, 'scope': 'native Mesa hardware metadata',
                               'gpu_execution': False}, indent=2) + '\n').encode())

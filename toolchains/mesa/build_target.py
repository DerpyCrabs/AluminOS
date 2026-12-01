#!/usr/bin/env python3
"""Build native Mesa compiler, image-layout and Vulkan frontend libraries."""
import argparse
import hashlib
import tarfile
import json
import os
import platform
from pathlib import Path
import socket
import re
import sys
import subprocess

from check_rust import cached_archive
from prepare import prepare, archive_root
from target_bindings import run as build_bindings, architecture, abi_flags, rust_target
from target_nak_c import run as build_nak_c, write_changed
from target_nak_bindings import run as build_nak_bindings
from target_nak_rust import run as build_nak_rust
from target_nil import run as build_nil
from build_host import run as build_host
from target_nvk import run as build_nvk, native_fourcc, native_cache_header
from target_intel_device import run as build_intel_device
from target_anv import run as build_anv, native_address_header


def verify_machines(output, count, arch="x86_64"):
    expected = {"x86_64": "Advanced Micro Devices X86-64", "aarch64": "AArch64"}[arch]
    machines = re.findall(r'^\s*Machine:\s*(.+)$', output, re.MULTILINE)
    if count < 1 or len(machines) != count or any(machine != expected for machine in machines):
        raise ValueError(f'target archive contains missing or non-{arch} ELF members')


def verify_symbols(output, required):
    defined = {parts[0] for line in output.splitlines()
               if len(parts := line.split()) >= 3 and parts[1] in ('T', 'W')}
    if missing := set(required) - defined:
        raise ValueError('target compiler implementation absent: ' + ', '.join(sorted(missing)))


def verify_native_bundle(members):
    required = {'libnir.a.p/nir.c.o', 'libmesa_util.a.p/os_time.c.o', 'nak_nir.o', 'bindings.o'}
    if required - set(members):
        raise ValueError('native Cargo NAK artifact lacks bundled compiler C objects')


INTEL_ARCHIVES = (
    'src/intel/compiler/brw/libintel_compiler.a',
    'src/intel/compiler/jay/libintel_compiler_jay.a',
    'src/intel/compiler/gen/libintel_compiler_gen.a',
    'src/intel/compiler/libintel_compiler_nir.a',
    'src/intel/isl/libisl.a',
    # Meson link_with does not merge these helpers into the static ISL archive.
    *(f'src/intel/isl/libisl_per_hw_ver{version}.a'
      for version in (40, 50, 60, 70, 75, 80, 90, 110, 120, 125, 200, 300, 350)),
    'src/intel/isl/libisl_tiled_memcpy.a',
    'src/intel/mda/libmda.a',
    'src/intel/decoder/libintel_decoder.a',
    'src/intel/decoder/libintel_decoder_gen.a',
    'src/intel/blorp/libblorp.a',
    'src/intel/shaders/libintel_shaders.a',
)


def enable_intel_compiler(meson):
    anchor = 'with_any_intel = [\n'
    if meson.count(anchor) != 1:
        raise ValueError('Mesa Intel compiler admission changed')
    return meson.replace(anchor, anchor + "  host_machine.system() == 'aluminos',\n")


def enable_intel_native_shaders(text):
    # Native ANV uses Mesa's real BLORP and internal CL/NIR kernels. This does
    # not enable the Linux Vulkan driver or its winsys.
    for condition, directory in (
        ('with_intel_hasvk or with_intel_vk or with_gallium_crocus or with_gallium_iris', 'blorp'),
        ('with_intel_vk or with_gallium_iris', 'shaders'),
    ):
        anchor = "if " + condition + "\n  subdir('" + directory + "')"
        if text.count(anchor) != 1:
            raise ValueError('Intel shader subdirectory admission changed')
        text = text.replace(anchor, "if host_machine.system() == 'aluminos' or " + condition +
                            "\n  subdir('" + directory + "')")
    return text


def native_isl_drm(text, drm):
    # ISL uses only the legacy tiling enum values, not the i915 ioctl ABI.
    anchor = '#include "drm-uapi/i915_drm.h"'
    if text.count(anchor) != 1:
        raise ValueError('ISL DRM include changed')
    names = set(re.findall(r'\bI915_TILING_[A-Z0-9_]+\b', text))
    if names != {'I915_TILING_NONE', 'I915_TILING_X', 'I915_TILING_Y'}:
        raise ValueError('ISL tiling contract changed')
    constants = []
    for name in sorted(names):
        values = re.findall(r'^#define\s+' + name + r'\s+(\d+)\s*$', drm, re.MULTILINE)
        if len(values) != 1:
            raise ValueError('missing or ambiguous i915 tiling constant: ' + name)
        constants.append('#define ' + name + ' ' + values[0])
    return text.replace(anchor, '\n'.join(constants))


def run(work, sdk):
    arch = architecture()
    intel_archives = list(INTEL_ARCHIVES)
    cache_archives = []
    if arch == 'x86_64':
        intel_archives.append('src/intel/isl/libisl_tiled_memcpy_sse41.a')
        cache_archives = ['src/util/libmesa_util_clflush.a', 'src/util/libmesa_util_clflushopt.a']

    work.mkdir(parents=True, exist_ok=True)
    pin = json.loads(Path(__file__).with_name('sources.json').read_text())['mesa']
    archive = cached_archive(work, 'mesa', pin)
    source = work / 'target-source'
    if not source.exists(): prepare(archive, source, pin)
    if json.loads((source / 'aluminos-source.json').read_text()) != pin:
        raise ValueError('target source pin mismatch')
    build_host(work)
    # Native compiler libraries are statically linked; they do not use a DSO loader.
    with archive.open('rb') as stream:
        if hashlib.file_digest(stream, 'sha256').hexdigest() != pin['sha256']:
            raise ValueError('cached Mesa archive hash mismatch')
        stream.seek(0)
        with tarfile.open(fileobj=stream, mode='r:*') as tar:
            meson = tar.extractfile(archive_root(pin) + '/meson.build').read().decode()
            intel_meson = tar.extractfile(archive_root(pin) + '/src/intel/meson.build').read().decode()
            intel_gem = tar.extractfile(archive_root(pin) + '/src/intel/common/intel_gem.h').read().decode()
            intel_decoder = tar.extractfile(archive_root(pin) + '/src/intel/decoder/intel_batch_decoder.c').read().decode()
            image_sources = {n: tar.extractfile(archive_root(pin) + '/src/vulkan/runtime/' + n).read().decode()
                             for n in ('vk_image.c', 'vk_image.h')}
            fourcc = tar.extractfile(archive_root(pin) + '/include/drm-uapi/drm_fourcc.h').read().decode()
            isl_drm = tar.extractfile(archive_root(pin) + '/src/intel/isl/isl_drm.c').read().decode()
            i915_drm = tar.extractfile(archive_root(pin) + '/include/drm-uapi/i915_drm.h').read().decode()
            log = tar.extractfile(archive_root(pin) + '/src/util/log.c').read().decode()
            native_sources = {name: tar.extractfile(archive_root(pin) + '/src/util/' + name).read().decode()
                              for name in ('os_time.c', 'os_misc.c')}
    write_changed(source / 'src/intel/common/intel_native_address.h', native_address_header(intel_gem).encode())
    decoder_header = '#include "intel/common/intel_gem.h"'
    if intel_decoder.count(decoder_header) != 1:
        raise ValueError('Intel batch decoder address include changed')
    write_changed(source / 'src/intel/decoder/intel_batch_decoder.c',
                  intel_decoder.replace(decoder_header, '#include "intel/common/intel_native_address.h"').encode())
    write_changed(source / 'src/intel/meson.build', enable_intel_native_shaders(intel_meson).encode())
    write_changed(source / 'src/intel/isl/isl_drm.c', native_isl_drm(isl_drm, i915_drm).encode())
    for name, text in image_sources.items():
        text = text.replace('#if DETECT_OS_LINUX || DETECT_OS_BSD',
                            '#if DETECT_OS_LINUX || DETECT_OS_BSD || defined(__aluminos__)')
        path = source / 'src/vulkan/runtime' / name
        if path.read_text() != text: path.write_text(text)
    fourcc_path = source / 'include/drm-uapi/drm_fourcc.h'
    if fourcc_path.read_text() != native_fourcc(fourcc):
        fourcc_path.write_text(native_fourcc(fourcc))
    native_time = Path(__file__).with_name('native_time.h').read_bytes()
    native_time_path = source / 'src/util/aluminos_native_time.h'
    if not native_time_path.exists() or native_time_path.read_bytes() != native_time:
        native_time_path.write_bytes(native_time)
    for name, text in native_sources.items():
        if name == 'os_time.c':
            text = text.replace('#if DETECT_OS_POSIX_LITE', '#if DETECT_OS_POSIX_LITE || defined(__aluminos__)')
            text = text.replace('#include "os_time.h"', '#include "os_time.h"\n#ifdef __aluminos__\n#include "aluminos_native_time.h"\n#endif')
            text = text.replace('#elif DETECT_OS_POSIX\n   usleep(usecs);', '#elif defined(__aluminos__)\n   aluminos_mesa_sleep_us(usecs);\n#elif DETECT_OS_POSIX\n   usleep(usecs);')
        else:
            text = text.replace('#elif DETECT_OS_FUCHSIA\n#include <unistd.h>', '#elif defined(__aluminos__)\n#include <unistd.h>\n#elif DETECT_OS_FUCHSIA\n#include <unistd.h>')
        path = source / 'src/util' / name
        if path.read_text() != text: path.write_text(text)
    # Process-name declarations are portable; only syslog requires POSIX.
    # The file logger also uses this declaration on non-POSIX platforms.
    old_log = '#if DETECT_OS_POSIX\n#include <syslog.h>\n#include "util/u_process.h"\n#endif'
    if log.count(old_log) != 1: raise ValueError('Mesa logger includes changed')
    log = log.replace(old_log, '#include "util/u_process.h"\n#if DETECT_OS_POSIX\n#include <syslog.h>\n#endif')
    if (source / 'src/util/log.c').read_text() != log:
        (source / 'src/util/log.c').write_text(log)
    old = "# check for dl support\ndep_dl = null_dep\nif host_machine.system() != 'windows'"
    if meson.count(old) != 1: raise ValueError('Mesa dl configuration changed')
    meson = meson.replace(old, "# check for dl support\ndep_dl = null_dep\nif not ['windows', 'aluminos'].contains(host_machine.system())")
    meson = meson.replace('with_any_vk = _vulkan_drivers.length() != 0',
                          "with_any_vk = _vulkan_drivers.length() != 0 or host_machine.system() == 'aluminos'")
    meson = enable_intel_compiler(meson)
    meson = meson.replace('with_gfx_compute = [\n', "with_gfx_compute = [\n  host_machine.system() == 'aluminos',\n")
    if (source / 'meson.build').read_text() != meson:
        (source / 'meson.build').write_text(meson)
    llvm = sdk / 'host/usr/lib/llvm-19/bin'
    sysroot = sdk / 'sysroots' / arch
    env = {k: v for k, v in os.environ.items() if k not in (
        'CPATH', 'C_INCLUDE_PATH', 'CPLUS_INCLUDE_PATH', 'LIBRARY_PATH', 'CFLAGS',
        'CXXFLAGS', 'CPPFLAGS', 'LDFLAGS', 'CMAKE_PREFIX_PATH', 'PYTHONPATH')}
    env.update(ALUMINOS_LLVM=str(llvm), LIBCLANG_PATH=str(llvm.parent/'lib'),
               PATH=':'.join(str(path) for path in (work / 'host-python/bin', work / 'host-build/src/compiler/clc',
                                                 work / 'host-build/src/compiler/spirv', sdk / 'host-browser/bin',
                                                 sdk / 'link-driver', llvm)) + ':' + os.environ['PATH'],
               LD_LIBRARY_PATH=str(sdk / ('host/usr/lib/' + platform.machine() + '-linux-gnu')),
               PKG_CONFIG_SYSROOT_DIR=str(sysroot), PKG_CONFIG_PATH='',
               PKG_CONFIG_LIBDIR=str(sysroot / 'usr/lib/pkgconfig') + ':' + str(sysroot / 'usr/share/pkgconfig'))
    resource = subprocess.check_output([str(llvm / 'clang'), '-print-resource-dir'], env=env, text=True).strip()
    flags = [f'--target={arch}-unknown-aluminos', '--sysroot=' + str(sysroot),
             '-ffreestanding', '-fno-stack-protector', '-fno-pic', '-fno-pie',
             '-ftls-model=local-exec', '-D__aluminos__=1', '-D_GNU_SOURCE=1',
             '-nostdinc', '-isystem', str(sysroot / 'usr/include'), '-isystem', resource + '/include',
             *abi_flags()]
    c = [str(llvm / 'clang'), *flags]
    cpp = [str(llvm / 'clang++'), '-nostdinc++', '-isystem', str(sysroot / 'usr/include/c++/v1'),
           *flags, '-fno-exceptions']
    # The freestanding link probes cannot supply the kernel's runtime adapters.
    # As in the browser SDK build, admit only functions defined in target libc.
    symbols = subprocess.check_output([str(llvm / 'llvm-nm'), '--defined-only', '--format=posix',
                                      str(sysroot / 'usr/lib/libc.a')], env=env, text=True)
    defined = {parts[0] for line in symbols.splitlines()
               if len(parts := line.split()) >= 3 and parts[1] in ('T', 'W')}
    functions = sorted(defined & {'clock_gettime', 'posix_memalign', 'aligned_alloc', 'sysconf'})
    properties = '\n'.join('has_function_' + name + ' = true' for name in functions)
    (work / 'target-libc-functions.json').write_text(json.dumps(functions, indent=2) + '\n')
    cross = work / f'{arch}-aluminos.ini'
    cross_text = f'''[binaries]
c = {c!r}
cpp = {cpp!r}
ar = '{llvm}/llvm-ar'
strip = '{llvm}/llvm-strip'
pkg-config = '/usr/bin/pkg-config'
[host_machine]
system = 'aluminos'
cpu_family = '{arch}'
cpu = '{arch}'
endian = 'little'
[properties]
needs_exe_wrapper = true
{properties}
[built-in options]
default_library = 'static'
b_staticpic = false
c_link_args = ['-nostdlib', '-static', '-fuse-ld=lld', '-Wl,-e,main']
cpp_link_args = ['-nostdlib', '-static', '-fuse-ld=lld', '-Wl,-e,main']
'''
    if not cross.exists() or cross.read_text() != cross_text:
        cross.write_text(cross_text)
    build = work / 'target-build'
    if not (build / 'build.ninja').exists():
        subprocess.run(['python3', '-m', 'mesonbuild.mesonmain', 'setup', str(build), str(source),
                        '--cross-file', str(cross), '--wrap-mode=nodownload', '--buildtype=release',
                        '-Dgallium-drivers=', '-Dvulkan-drivers=', '-Dplatforms=',
                        '-Dglx=disabled', '-Degl=disabled', '-Dopengl=false', '-Dgles1=disabled',
                        '-Dgles2=disabled', '-Dgbm=disabled', '-Dbuild-tests=false',
                        '-Dmesa-clc=system', '-Dllvm=disabled', '-Dshader-cache=disabled'], env=env, check=True)
    subprocess.run(['python3', '-m', 'mesonbuild.mesonmain', 'configure', str(build),
                    '-Dxmlconfig=disabled', '-Dvideo-codecs=h264dec', '-Dintel-elk=false', '-Dmesa-clc=system'], env=env, check=True)
    subprocess.run(['ninja', '-C', str(build), '-j4', 'src/compiler/nir/libnir.a',
                    'src/compiler/spirv/libvtn.a', 'src/util/libxmlconfig.a', 'src/util/blake3/libblake3.a',
                    'src/compiler/libcompiler.a', 'src/util/libmesa_util.a',
                    'src/util/libmesa_util_simd.a', *cache_archives, 'src/c11/impl/libmesa_util_c11.a',
                    'src/vulkan/util/libvulkan_util.a', 'src/vulkan/runtime/libvulkan_lite_runtime.a',
                    'src/vulkan/runtime/libvulkan_runtime.a', 'src/vulkan/runtime/libvulkan_instance.a',
                    'src/vulkan/wsi/libvulkan_wsi.a', 'src/git_sha1.h'], env=env, check=True)
    # Compile the modern Intel backend against the same freestanding SDK and
    # pinned Mesa revision as NVK. Linux KMD/device opening is not linked here.
    subprocess.run(['ninja', '-C', str(build), '-j4', *intel_archives], env=env, check=True)
    build_intel_device(work, sdk, env)
    build_anv(work, sdk, env)
    build_bindings(work, sdk, env)
    build_nak_c(work, sdk, env)
    build_nvk(work, sdk, env)
    # Rust bundles whole-archive inputs as nested archives. Meson's thin
    # archives contain relative object paths, which break after relocation.
    # Materialize ordinary archives before passing them to Cargo.
    dispatch = work / 'target-dispatch'
    dispatch.mkdir(exist_ok=True)
    for relative in ('target-nvk/libnvk.a',
                     'target-intel-device/libintel_native_device.a',
                     'target-anv/libanv_native_frontend.a',
                     'target-build/src/vulkan/runtime/libvulkan_lite_runtime.a',
                     'target-build/src/vulkan/runtime/libvulkan_instance.a',
                     'target-build/src/vulkan/runtime/libvulkan_runtime.a',
                     'target-build/src/vulkan/util/libvulkan_util.a',
                     *('target-build/' + name for name in intel_archives)):
        original = work / relative
        destination = dispatch / original.name
        temporary = destination.with_suffix('.tmp.a')
        if any(c in str(original) + str(temporary) for c in '\n\r'):
            raise ValueError('invalid archive path')
        subprocess.run([str(llvm / 'llvm-ar'), '-M'],
                       input=f'CREATE {temporary}\nADDLIB {original}\nSAVE\nEND\n',
                       text=True, env=env, check=True)
        data = temporary.read_bytes()
        if not data.startswith(b'!<arch>\n'):
            raise ValueError('dispatch archive must own its object bytes')
        write_changed(destination, data)
        temporary.unlink()
    # Admit actual compiler implementations, not empty/stub archives or host
    # objects. These are build artifacts; no GPU execution is claimed here.
    intel_receipt = {}
    for relative in (*intel_archives, 'libintel_native_device.a', 'libanv_native_frontend.a'):
        archive = dispatch / Path(relative).name
        members = subprocess.check_output([str(llvm / 'llvm-ar'), 't', str(archive)], env=env, text=True).splitlines()
        headers = subprocess.check_output([str(llvm / 'llvm-readelf'), '-h', str(archive)], env=env, text=True)
        verify_machines(headers, len(members), arch)
        intel_receipt[archive.name] = dict(objects=len(members), sha256=hashlib.sha256(archive.read_bytes()).hexdigest())
    for name, required in {
        'libintel_compiler.a': ['brw_compile_vs', 'brw_compile_fs', 'brw_compiler_create'],
        'libintel_compiler_jay.a': ['jay_compile'],
        'libintel_compiler_nir.a': ['intel_nir_lower_printf'],
        'libisl.a': ['isl_surf_init_s'],
        'libintel_native_device.a': ['aluminos_intel_device_info'],
        'libanv_native_frontend.a': ['aluminos_anv_create_instance', 'anv_CreateBuffer',
                                    'anv_CreateImage', 'anv_shader_create', 'gfx125_init_device_state',
                                    'aluminos_anv_enumerate', 'anv_physical_device_destroy',
                                    'aluminos_anv_queue_exec_locked', 'aluminos_anv_queue_exec_async',
                                    'anv_cmd_buffer_chain_command_buffers'],
    }.items():
        symbols = subprocess.check_output([str(llvm / 'llvm-nm'), '--format=posix', str(dispatch / name)], env=env, text=True)
        verify_symbols(symbols, required)
    write_changed(work / 'target-intel-compiler.json',
                  (json.dumps(dict(revision=pin['revision'], target=f'{arch}-unknown-aluminos',
                                   archives=intel_receipt, gpu_execution=False), indent=2) + '\n').encode())
    build_nak_bindings(work, env)
    build_nak_rust(work, env)
    build_nil(work, sdk, env)
    native_result = subprocess.run(['cargo', 'build', '--manifest-path', str(Path(__file__).with_name('native') / 'Cargo.toml'),
                    '-p', 'aluminos-mesa-native-nak', '-p', 'aluminos-mesa-native-nil', '--locked', '--release', '--message-format=json-render-diagnostics',
                    '-Zbuild-std=core,alloc', '-Zbuild-std-features=', '-Zjson-target-spec', '--target',
                    rust_target()],
                   env=dict(env, ALUMINOS_MESA_WORK=str(work), CARGO_TARGET_DIR=str(work / 'native-cargo')), stdout=subprocess.PIPE, text=True)
    native_events = native_result.stdout
    (work / 'native-cargo-events.jsonl').write_text(native_events)
    for line in native_events.splitlines():
        event = json.loads(line)
        if event.get('reason') == 'compiler-message' and event['message']['level'] == 'error':
            print(event['message'].get('rendered', ''), end='', flush=True)
    native_result.check_returncode()
    artifacts = []
    for line in native_events.splitlines():
        event = json.loads(line)
        if event.get('reason') == 'compiler-artifact' and event['target']['name'] == 'aluminos_mesa_native_nak':
            artifacts.extend(Path(path) for path in event['filenames'] if path.endswith('.rlib'))
    if len(artifacts) != 1: raise ValueError('expected one native Cargo NAK artifact')
    members = subprocess.check_output([str(llvm / 'llvm-ar'), 't', str(artifacts[0])], env=env, text=True).splitlines()
    verify_native_bundle(members)
    (work / 'native-cargo-receipt.json').write_text(json.dumps({
        'artifact': str(artifacts[0]), 'sha256': hashlib.sha256(artifacts[0].read_bytes()).hexdigest(),
        'members': len(members), 'scope': 'Cargo dependency with bundled native C libraries; no guest execution',
    }, indent=2) + '\n')
    report = {}
    for relative, required in [
            ('src/compiler/nir/libnir.a', ['nir_shader_create', 'nir_opt_dce', 'nir_opt_algebraic']),
            ('src/compiler/libcompiler.a', ['glsl_type_singleton_init_or_ref']),
            ('src/util/libmesa_util.a', ['ralloc_size', '_mesa_hash_table_create', 'os_time_sleep']),
            ('src/util/libmesa_util_simd.a', ['util_streaming_load_memcpy']),
            ('src/c11/impl/libmesa_util_c11.a', ['c23_timespec_get']),
            ('../target-nak-c/libnak_c.a', ['nak_preprocess_nir', 'nak_postprocess_nir']),
            ('../target-nil/libnil_c.a', ['util_format_is_srgb__extern']),
            ('../target-nvk/libnvk.a', ['nvk_CreateInstance', 'nvk_CreateDevice', 'nvk_CmdDraw',
                                       'nvk_CmdDispatchBase', 'nvk_create_native_physical_device']),
            ('src/vulkan/runtime/libvulkan_instance.a', ['vk_instance_init']),
            ('src/vulkan/runtime/libvulkan_lite_runtime.a', ['vk_device_init']),
            ('src/vulkan/runtime/libvulkan_runtime.a', ['vk_pipeline_cache_object_unref'])]:
        archive_path = build / relative
        members = subprocess.check_output([str(llvm / 'llvm-ar'), 't', str(archive_path)], env=env, text=True).splitlines()
        headers = subprocess.check_output([str(llvm / 'llvm-readelf'), '-h', str(archive_path)], env=env, text=True)
        verify_machines(headers, len(members), arch)
        symbols = subprocess.check_output([str(llvm / 'llvm-nm'), '--defined-only', '--format=posix',
                                          str(archive_path)], env=env, text=True)
        verify_symbols(symbols, required)
        (work / (archive_path.stem + '-headers.txt')).write_text(headers)
        (work / (archive_path.stem + '-symbols.txt')).write_text(symbols)
        report[relative] = {f'elf_{arch}_objects': len(members), 'required_symbols': required,
                            'sha256': hashlib.sha256(archive_path.read_bytes()).hexdigest()}
    (work / 'target-compiler-result.json').write_text(json.dumps({
        'scope': 'native compiler and Vulkan frontend archives; NVK is not linked or GPU-executed',
        'sdk': str(sdk), 'libraries': report,
    }, indent=2) + '\n')
    print(f'Native Mesa archives: {arch} objects and compiler/Vulkan implementation symbols verified.', flush=True)



if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--work', type=Path, required=True)
    parser.add_argument('--sdk', type=Path, default=Path(__file__).resolve().parents[2] / 'target/current-sdk')
    args = parser.parse_args()
    root=Path(__file__).resolve().parents[2]
    sys.path.insert(0,str(root/'scripts'))
    from build_stage import stage, outputs
    work=args.work.resolve();sdk=args.sdk.resolve()
    # Unchanged Mesa must not reconfigure Meson, unpack sources, regenerate
    # bindings or enumerate every archive symbol during a kernel-only edit.
    directories={'target-build','target-nvk','target-dispatch','target-nak-c','target-intel-device','target-anv'}
    # The same manifests consumed by native/build.rs own the generated Rust
    # roots; adding a crate cannot silently omit its outputs from invalidation.
    directories.update(path.read_text().strip()
                       for path in (root/'toolchains/mesa/native').glob('*/source.txt'))
    stage(work/'build-stage.json',
          [root/'toolchains/mesa',root/'scripts/build_stage.py',
           root/'arch/x86_64/x86_64-unknown-none.json',root/'rust-toolchain.toml',
           native_cache_header(root, architecture()),root/'toolchains/cxx/current/target.py',
           root/'Cargo.toml',root/'Cargo.lock',root/'.cargo'],
          lambda: run(work,sdk),
          lambda _: [work/name for name in sorted(directories)]+[work/'target-compiler-result.json',work/'target-intel-compiler.json'],
          dependency=outputs([sdk/'sysroots',sdk/'host/usr/lib/llvm-19/bin']))

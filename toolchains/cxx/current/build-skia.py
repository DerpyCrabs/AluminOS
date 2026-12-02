#!/usr/bin/env python3
"""Build pinned current Skia Ganesh/Vulkan with the existing native ABI profile."""
import argparse
import hashlib
import importlib.util
import json
import os
import platform
from pathlib import Path
from target import architecture, abi_flags
import shutil
import subprocess
import sys
import time

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parents[1] / 'mesa'))
from build_target import verify_machines
spec = importlib.util.spec_from_file_location('native_rust_build', HERE/'build-rust.py')
native_rust_build = importlib.util.module_from_spec(spec)
spec.loader.exec_module(native_rust_build)
write_generated = native_rust_build.write_generated


def configuration(sdk, work):
    """Complete native Ganesh profile, independent of prior build directories."""
    llvm = sdk/'host/usr/lib/llvm-19/bin'
    sysroot = sdk/f'sysroots/{architecture()}'
    values = dict(target_os='aluminos', target_cpu={'x86_64': 'x64', 'aarch64': 'arm64'}[architecture()], is_official_build=True,
                  is_component_build=False, is_trivial_abi=False, ar=str(llvm/'llvm-ar'),
                  extra_cflags=['-DSK_BUILD_FOR_UNIX','-Wno-error','-fno-pic','-fno-pie'])
    for option in ('enable_tools','enable_gpu_debug_layers','enable_graphite','enable_pdf',
                   'enable_skottie','enable_svg','enable_precompile','use_gl','use_metal','use_dawn',
                   'use_expat','use_piex','use_libjpeg_turbo_decode','use_libjpeg_turbo_encode',
                   'use_libpng_decode','use_libpng_encode','use_libwebp_decode','use_libwebp_encode',
                   'use_wuffs','use_dng_sdk','use_zlib','use_xps','use_partition_alloc'):
        values['skia_'+option] = False
    for option in ('enable_ganesh','use_vulkan','use_freetype','use_fontconfig','use_harfbuzz','use_icu',
                   'use_system_freetype2','use_system_harfbuzz','use_system_icu'):
        values['skia_'+option] = True
    for option in ('jpeg','png','webp'):
        values['skia_use_no_'+option+'_encode'] = True
    values['skia_system_freetype2_include_path'] = str(sysroot/'usr/include/freetype2')
    flags = [f'--target={architecture()}-unknown-aluminos','--sysroot='+str(sysroot),
             '-D__aluminos__=1','-D_GNU_SOURCE=1','-ffreestanding','-fno-stack-protector',
             *abi_flags(),'-fno-pic','-fno-pie',
             '-ftls-model=local-exec']
    ccache = shutil.which('ccache') if os.environ.get('ALUMINOS_DISABLE_CCACHE') != '1' else None
    for key, name in (('cc','clang'),('cxx','clang++')):
        compiler = [str(llvm/name), *flags]
        if key == 'cxx':
            compiler += ['-nostdinc++','-isystem',str(sysroot/'usr/include/c++/v1'),'-fno-exceptions']
        if ccache:
            compiler.insert(0, ccache)
        wrapper = work/(key+'-driver')
        # The pinned HarfBuzz GN target hardcodes /usr/include/harfbuzz.
        # A compiler sysroot does not relocate absolute -I/-isystem arguments.
        write_generated(wrapper, '#!/usr/bin/python3\nimport os,sys\na='+repr(compiler)+'\n'
                        'root='+repr(str(sysroot))+'\n'
                        'args=[]\n'
                        'for arg in sys.argv[1:]:\n'
                        '    for prefix in ("", "-I", "-isystem"):\n'
                        '        path=arg[len(prefix):] if arg.startswith(prefix) else ""\n'
                        '        if path == "/usr/include" or path.startswith("/usr/include/"):\n'
                        '            arg=prefix+root+path\n'
                        '            break\n'
                        '    args.append(arg)\n'
                        'os.execv(a[0],a+args)\n',0o755)
        values[key] = str(wrapper)
    return values


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ('sources', 'sdk', 'work'):
        parser.add_argument('--' + name, type=Path, required=True)
    args = parser.parse_args()
    source, sdk, work = (getattr(args, key).resolve() for key in ('sources', 'sdk', 'work'))
    source = source / 'skia'
    work.mkdir(parents=True, exist_ok=True)
    values = configuration(sdk, work)
    write_generated(work / 'args.gn', ''.join(f'{key} = {json.dumps(value)}\n' for key, value in values.items()))
    env = dict(os.environ, LD_LIBRARY_PATH=str(sdk/('host/usr/lib/' + platform.machine() + '-linux-gnu')), PYTHONPATH=str(sdk/'host/python'))
    env['PATH'] = str(sdk/'host/python/bin') + ':' + env.get('PATH', '')
    for key in ('CPATH', 'C_INCLUDE_PATH', 'CPLUS_INCLUDE_PATH', 'LIBRARY_PATH', 'CFLAGS', 'CXXFLAGS', 'CPPFLAGS', 'LDFLAGS'):
        env.pop(key, None)
    commands = [[str(sdk/'host-browser/bin/gn'), 'gen', str(work), '--fail-on-unused-args'],
                [str(sdk/'host/python/bin/ninja'), '-C', str(work), '-j', str(os.cpu_count() or 8), 'skia']]
    stamp = str(time.time_ns())
    receipt = {'source': str(source), 'args': values, 'commands': commands, 'steps': []}
    code = 0
    for index, command in enumerate(commands):
        log = work / f'{stamp}-{index}.log'
        with log.open('w') as output:
            code = subprocess.run(command, cwd=source, env=env, stdout=output, stderr=subprocess.STDOUT).returncode
        receipt['steps'].append({'log': str(log), 'exit_code': code})
        if code: break
    if not code:
        archive = work/'libskia.a'
        llvm = sdk/'host/usr/lib/llvm-19/bin'
        def output(*command): return subprocess.check_output(list(map(str, command)), env=env, text=True)
        members = output(llvm/'llvm-ar', 't', archive).splitlines()
        verify_machines(output(llvm/'llvm-readelf', '-h', archive), len(members), architecture())
        if 'GrDirectContexts::MakeVulkan(' not in output(llvm/'llvm-nm', '--defined-only', '--demangle', archive):
            raise ValueError('Missing actual Ganesh Vulkan implementation')
        receipt.update(archive=str(archive), archive_sha256=hashlib.sha256(archive.read_bytes()).hexdigest(), members=len(members))
    receipt['exit_code'] = code
    path = work / (stamp + '.json')
    path.write_text(json.dumps(receipt, indent=2) + '\n')
    print(json.dumps({'receipt': str(path), 'exit_code': code}), flush=True)
    raise SystemExit(code)


if __name__ == '__main__': main()

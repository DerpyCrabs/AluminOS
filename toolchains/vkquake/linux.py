#!/usr/bin/env python3
"""Build the Linux comparison from the same authenticated upstream revisions."""
import hashlib
import json
import os
import re
from pathlib import Path
import shutil
import subprocess
import sys
import tarfile
import tempfile
import time

ROOT = Path(__file__).resolve().parents[2]


def digest(path):
    with path.open('rb') as stream:
        return hashlib.file_digest(stream, 'sha256').hexdigest()


def main():
    if os.uname().machine != 'x86_64':
        raise ValueError('Linux comparison is built on the x86 runner')
    work = ROOT/'target/vkquake-linux'
    work.mkdir(parents=True, exist_ok=True)
    invocation = ROOT/'target/xtask/logs'/f'run-{time.time_ns()}-{os.getpid()}'
    invocation.mkdir()
    print('Invocation: '+str(invocation), flush=True)
    game = json.loads((ROOT/'toolchains/vkquake/source.json').read_text())
    mesa = json.loads((ROOT/'toolchains/mesa/sources.json').read_text())['mesa']
    checksum, name, url = next(line.split() for line in (ROOT/'toolchains/cxx/browser-artifacts.lock').read_text().splitlines() if ' sdl-' in line)
    pins = {'sdl': dict(sha256=checksum, url=url), 'mesa': mesa, 'vkquake': game}
    result = dict(sources=pins, steps=[], passed=False)
    environment = dict(os.environ)
    for key in ('CPATH','C_INCLUDE_PATH','CPLUS_INCLUDE_PATH','LIBRARY_PATH','CFLAGS','CXXFLAGS','CPPFLAGS','LDFLAGS','PKG_CONFIG_SYSROOT_DIR','PKG_CONFIG_LIBDIR','LD_LIBRARY_PATH'):
        environment.pop(key, None)
    llvm = ROOT/'target/current-sdk/host/usr/lib/llvm-19/bin'
    environment.update(CC=str(llvm/'clang'), CXX=str(llvm/'clang++'), AR=str(llvm/'llvm-ar'))
    result['compiler'] = subprocess.check_output([str(llvm/'clang'),'--version'],text=True).strip()
    prefix = work/'install'
    environment['PKG_CONFIG_PATH'] = str(prefix/'lib/pkgconfig')
    environment['PATH'] = str(Path.home()/'.cargo/bin')+':'+environment['PATH']

    def run(argv, timeout=1800):
        log = invocation/f'{len(result["steps"])}.log'
        print('Linux build: '+' '.join(map(str,argv[:4])), flush=True)
        with log.open('w') as output:
            status = subprocess.run(list(map(str,argv)), env=environment, stdout=output, stderr=subprocess.STDOUT, timeout=timeout).returncode
        result['steps'].append(dict(argv=list(map(str,argv)), exit_code=status, log=str(log)))
        (invocation/'result.json').write_text(json.dumps(result,indent=2)+'\n')
        if status:
            print('\n'.join(log.read_text(errors='replace').splitlines()[-30:]), flush=True)
            raise RuntimeError('Linux build failed: '+str(log))

    from prepare import reconcile, source_archive
    sources = {}
    archives = {}
    for component, pin in pins.items():
        archive = source_archive(ROOT, pin) if component == 'vkquake' else work/(component+'.tar.gz')
        archives[component] = archive
        if not archive.exists():
            pending = archive.with_suffix('.download')
            run(['curl','-fL','--max-time','180',pin['url'],'-o',pending], 190)
            if digest(pending) != pin['sha256']:
                raise ValueError(component+' download digest mismatch')
            pending.replace(archive)
        if digest(archive) != pin['sha256']:
            raise ValueError(component+' source digest mismatch')
        source = work/(component+'-'+pin['sha256'])
        if not source.exists():
            with tempfile.TemporaryDirectory(dir=work) as temporary:
                with tarfile.open(archive) as tar:
                    roots = {member.name.split('/')[0] for member in tar.getmembers()}
                    if len(roots) != 1: raise ValueError('ambiguous archive root')
                    tar.extractall(temporary, filter='data')
                (Path(temporary)/roots.pop()).rename(source)
        sources[component] = source
    result.update(reconcile(archives["vkquake"], sources["vkquake"], pins["vkquake"],
        [ROOT/"toolchains/vkquake/benchmark.patch",ROOT/"toolchains/vkquake/lifecycle.patch",ROOT/"toolchains/vkquake/pipeline-cache.patch"]))
    run([sys.executable, ROOT/'toolchains/vkquake/test_measurement_boundary.py', sources['vkquake'], invocation/'measurement-boundary'])
    venv = work/'python'
    requirements = 'Mako==1.3.10\nPyYAML==6.0.3\n'
    stamp = venv/'aluminos-requirements'
    if not stamp.exists() or stamp.read_text() != requirements:
        run(['python3','-m','venv','--system-site-packages',venv])
        run([venv/'bin/python','-m','pip','install','--disable-pip-version-check',*requirements.splitlines()])
        stamp.write_text(requirements)
    environment['PATH'] = str(venv/'bin')+':'+environment['PATH']
    environment['PYTHONPATH'] = subprocess.check_output([
        str(venv/'bin/python'),'-c','import sysconfig; print(sysconfig.get_path("purelib"))'],text=True).strip()
    sdl_build = work/'sdl-build'
    cmake_setup = ['cmake']
    cache=sdl_build/'CMakeCache.txt'
    if cache.exists():
        previous=dict(re.findall(r'^CMAKE_(C|CXX)_COMPILER:[^=]+=(.+)$',cache.read_text(),re.M))
        if previous.get('C')!=environment['CC'] or previous.get('CXX')!=environment['CXX']:
            # CMake's automatic compiler-change reset drops the supplied profile.
            # Clear that old cache first, then apply the complete profile once.
            cmake_setup.append('--fresh')
    run(cmake_setup+['-S',sources['sdl'],'-B',sdl_build,'-G','Ninja',
         '-DCMAKE_C_COMPILER='+environment['CC'],'-DCMAKE_CXX_COMPILER='+environment['CXX'],
         '-DCMAKE_BUILD_TYPE=Release','-DCMAKE_INSTALL_PREFIX='+str(prefix),'-DCMAKE_INSTALL_LIBDIR=lib',
         '-DSDL_SHARED=ON','-DSDL_STATIC=OFF','-DSDL_TESTS=OFF','-DSDL_TEST_LIBRARY=OFF',
         '-DSDL_X11=ON','-DSDL_WAYLAND=OFF','-DSDL_KMSDRM=ON','-DSDL_VULKAN=ON',
         '-DSDL_UNIX_CONSOLE_BUILD=OFF'])
    run(['cmake','--build',sdl_build,'--parallel','4'])
    run(['cmake','--install',sdl_build])
    for component, options in (
        ('mesa',['-Dvulkan-drivers=nouveau,intel','-Dgallium-drivers=','-Dplatforms=x11,wayland',
                 '-Dllvm=enabled','-Dglx=disabled','-Degl=disabled','-Dgbm=disabled','-Dbuild-tests=false']),
        ('vkquake',['-Duse_sdl3=enabled','-Duse_vulkan_loader=enabled','-Ddo_userdirs=enabled'])):
        if component == 'mesa':
            tools = work/'host-tools'
            for package, executable, version in (('bindgen-cli','bindgen','0.72.1'),('cbindgen','cbindgen','0.29.2')):
                binary = tools/'bin'/executable
                if not binary.exists():
                    run(['cargo','install','--locked','--version',version,'--jobs','4','--root',tools,package])
                actual = subprocess.check_output([str(binary),'--version'], text=True).strip()
                if actual != executable+' '+version: raise ValueError('unexpected '+executable+' version')
            environment['PATH'] = str(tools/'bin')+':'+environment['PATH']
        build = work/(component+'-build')
        setup = ['meson','setup']
        if (build/'meson-private/coredata.dat').exists():
            compilers = json.loads((build/'meson-info/intro-compilers.json').read_text())['host']
            # Meson retains its compiler across reconfigure; replace the cache
            # once when migrating the same build directory to the shared SDK.
            same = all(compilers.get(language,{}).get('exelist') == [environment[key]]
                       for language,key in (('c','CC'),('cpp','CXX')) if language in compilers)
            setup.append('--reconfigure' if same else '--wipe')
        run(setup+[build,sources[component],'--prefix',prefix,'--libdir','lib','--buildtype=release',*options])
        run(['ninja','-C',build,'-j4'])
        if component == 'mesa': run(['meson','install','-C',build])
    result.update(passed=True, executable=str(work/'vkquake-build/vkquake'), prefix=str(prefix))
    (invocation/'result.json').write_text(json.dumps(result,indent=2)+'\n')
    (work/'build.json').write_text(json.dumps(result,indent=2)+'\n')
    print('Linux comparison build: '+str(work/'build.json'), flush=True)
    from linux_root import prepare
    prepare(work, invocation)

if __name__ == '__main__':
    main()

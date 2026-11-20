#!/usr/bin/env python3
"""Build SDL's native platform library without changing the shared browser SDK."""
import hashlib
import json
import os
import platform
from pathlib import Path
import shutil
import subprocess
import tarfile
import tempfile
import sys
sys.path.insert(0, str(Path(__file__).resolve().parents[1]/"cxx/current"))
from target import architecture


def build(root, sdk, invocation):
    work = root/'target/sdl-port'
    work.mkdir(parents=True, exist_ok=True)
    lock = root/'toolchains/cxx/browser-artifacts.lock'
    expected, archive_name, url = next(line.split() for line in lock.read_text().splitlines()
                                      if ' sdl-' in line)
    archive = work/archive_name
    if not archive.exists():
        cached = sdk/'downloads'/archive_name
        if cached.exists():
            shutil.copyfile(cached, archive)
        else:
            subprocess.run(['curl', '-fL', '--max-time', '120', url, '-o', str(archive)], check=True)
    with archive.open('rb') as stream:
        if hashlib.file_digest(stream, 'sha256').hexdigest() != expected:
            raise ValueError('SDL source checksum mismatch')
    inputs = [root/'personality/libc/patches/sdl-aluminos.patch',
              root/'toolchains/sdl/native-audio.patch',
              root/'personality/sdl/SDL_aluminosaudio.c',
              root/'toolchains/cxx/current/services/NativeAudioApi.h',
              root/'toolchains/sdl/native-video.patch',
              *sorted((root/'personality/sdl').glob('SDL_aluminosvideo.*')),
              root/'personality/sdl/SDL_aluminosvulkan.c',
              root/'personality/sdl/window-v1.h']
    camera_patch = root/'toolchains/sdl/native-camera.patch'
    camera_sources = [root/'personality/sdl/SDL_aluminoscamera.c', root/'personality/sdl/camera-v1.h']
    identity = hashlib.sha256(bytes.fromhex(expected))
    for path in [*inputs, camera_patch, *camera_sources]:
        identity.update(path.read_bytes())
    source = work/('source-'+expected)
    source_stamp = source/'aluminos-inputs.sha256'
    if not source_stamp.exists() or source_stamp.read_text().strip() != identity.hexdigest():
        with tempfile.TemporaryDirectory(prefix='.source-', dir=work) as stage:
            with tarfile.open(archive) as tar:
                members = tar.getmembers()
                roots = {m.name.split('/')[0] for m in members}
                if len(roots) != 1:
                    raise ValueError('unexpected SDL archive roots')
                tar.extractall(stage, filter='data')
            extracted = Path(stage)/roots.pop()
            for patch in (inputs[0], inputs[1], inputs[4], camera_patch):
                subprocess.run(['patch', '--batch', '--silent', '-p1', '-i', str(patch)],
                               cwd=extracted, check=True)
            driver = extracted/'src/audio/aluminos'
            driver.mkdir()
            for path in inputs[2:4]:
                shutil.copyfile(path, driver/path.name)
            camera = extracted/'src/camera/aluminos'
            camera.mkdir()
            for path in camera_sources:
                shutil.copyfile(path, camera/path.name)
            video = extracted/'src/video/aluminos'
            video.mkdir()
            for path in inputs[5:]:
                shutil.copyfile(path, video/path.name)
            if source.exists():
                # Preserve unchanged file mtimes: changing one adapter must not
                # recompile all of SDL or invalidate the public-API test build.
                subprocess.run(['rsync', '-rc', '--links', str(extracted)+'/', str(source)+'/'], check=True)
            else:
                extracted.rename(source)
            source_stamp.write_text(identity.hexdigest()+'\n')
    llvm = sdk/'host/usr/lib/llvm-19/bin'
    env = dict(os.environ, ALUMINOS_ARCH=architecture(), ALUMINOS_LLVM=str(llvm),
               PATH=str(sdk/'host/python/bin')+os.pathsep+os.environ.get('PATH', ''),
               PYTHONPATH=str(sdk/'host/python'),
               ALUMINOS_SYSROOT=str(sdk/f'sysroots/{architecture()}'),
               LD_LIBRARY_PATH=str(sdk / ('host/usr/lib/' + platform.machine() + '-linux-gnu')))
    for name in ('CPATH', 'C_INCLUDE_PATH', 'CPLUS_INCLUDE_PATH', 'LIBRARY_PATH',
                 'CFLAGS', 'CXXFLAGS', 'CPPFLAGS', 'LDFLAGS'):
        env.pop(name, None)
    sysroot = sdk/f'sysroots/{architecture()}'
    env.update(PKG_CONFIG_SYSROOT_DIR=str(sysroot),
               PKG_CONFIG_LIBDIR=str(sysroot/'usr/lib/pkgconfig')+':'+str(sysroot/'usr/share/pkgconfig'),
               PKG_CONFIG_PATH='')
    install = work/'install'
    options = dict(SDL_SHARED='OFF', SDL_STATIC='ON', SDL_TESTS='OFF', SDL_TEST_LIBRARY='OFF',
                   SDL_EXAMPLES='OFF', SDL_X11='OFF', SDL_WAYLAND='OFF', SDL_KMSDRM='OFF',
                   SDL_AUDIO='ON', SDL_DUMMYAUDIO='OFF', SDL_DISKAUDIO='OFF',
                   SDL_ALSA='OFF', SDL_PULSEAUDIO='OFF', SDL_PIPEWIRE='OFF',
                   SDL_JACK='OFF', SDL_SNDIO='OFF', SDL_DBUS='OFF', SDL_LIBUDEV='OFF',
                   SDL_VIDEO='ON', SDL_DUMMYVIDEO='OFF', SDL_OFFSCREEN='OFF', SDL_RENDER='ON', SDL_CAMERA='ON', SDL_SENSOR='OFF',
                   SDL_HAPTIC='OFF', SDL_OPENGL='OFF', SDL_OPENGLES='OFF', SDL_VULKAN='ON',
                   # Headers describe libc syntax, not native process/signal
                   # facilities. SDL uses window events and native task joins.
                   SDL_PROCESS='OFF',
                   SDL_UNIX_CONSOLE_BUILD='ON', CMAKE_INSTALL_PREFIX=str(install),
                   CMAKE_INSTALL_LIBDIR='lib', CMAKE_BUILD_TYPE='Release',
                   CMAKE_TOOLCHAIN_FILE=str(root/'toolchains/cxx/cmake/aluminos.cmake'))
    build_dir = work/('build-'+expected)
    commands = [ ['cmake', '-S', str(source), '-B', str(build_dir), '-G', 'Ninja',
                 *['-D'+key+'='+value for key, value in options.items()]],
                ['cmake', '--build', str(build_dir), '--parallel', '8'],
                ['cmake', '--install', str(build_dir)] ]
    receipt = dict(source_sha256=expected, inputs={str(p.relative_to(root)): hashlib.sha256(p.read_bytes()).hexdigest() for p in inputs}, steps=[])
    for index, command in enumerate(commands):
        log = invocation/f'sdl-{index}.log'
        with log.open('w') as output:
            status = subprocess.run(command, env=env, stdout=output, stderr=subprocess.STDOUT).returncode
        receipt['steps'].append(dict(command=command, exit_code=status, log=str(log)))
        (invocation/'sdl.json').write_text(json.dumps(receipt, indent=2)+'\n')
        if status:
            raise RuntimeError('SDL build failed: '+str(log))
    return install

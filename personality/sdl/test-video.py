#!/usr/bin/env python3
"""Runner-only test: real SDL public API, simulated native window owner.

No GPU or physical output claim: surface creation intentionally returns failure.
"""
import argparse
from pathlib import Path
import subprocess
import time

root = Path(__file__).resolve().parents[2]
parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument('--source', required=True, type=Path)
args = parser.parse_args()
source = args.source.resolve()
for path in (root/'personality/sdl').glob('SDL_aluminosvideo.*'):
    if path.read_bytes() != (source/'src/video/aluminos'/path.name).read_bytes():
        raise SystemExit('Test source does not match current adapter: '+str(path))
output = root/'target/sdl-video-tests'/str(time.time_ns())
output.mkdir(parents=True)
build = root/'target/sdl-video-tests'/('build-'+source.name)
options = {'SDL_ALUMINOS_NATIVE':'ON','SDL_SHARED':'OFF','SDL_STATIC':'ON',
           'SDL_TESTS':'OFF','SDL_TEST_LIBRARY':'OFF','SDL_EXAMPLES':'OFF',
           'SDL_AUDIO':'OFF','SDL_X11':'OFF','SDL_WAYLAND':'OFF','SDL_KMSDRM':'OFF',
           'SDL_OPENGL':'OFF','SDL_OPENGLES':'OFF','SDL_RENDER':'OFF','SDL_GPU':'OFF',
           'SDL_CAMERA':'ON','SDL_SENSOR':'OFF','SDL_HAPTIC':'OFF','SDL_JOYSTICK':'OFF',
           'SDL_DUMMYVIDEO':'OFF','SDL_OFFSCREEN':'OFF','SDL_UNIX_CONSOLE_BUILD':'ON',
           'CMAKE_BUILD_TYPE':'Release'}
commands = [ ['cmake','-S',str(source),'-B',str(build),'-G','Ninja',
              *['-D'+k+'='+v for k,v in options.items()]],
             ['cmake','--build',str(build),'--parallel','8'],
             ['cc','-std=c11','-Wall','-Wextra','-Werror',
              '-I'+str(source/'include'), '-I'+str(source/'src/video/khronos'),
              '-I'+str(root/'personality/sdl'),str(root/'personality/sdl/video-test.c'),
              str(root/'personality/sdl/camera-lifecycle-test.c'),
              str(build/'libSDL3.a'),'-pthread','-lm','-ldl','-o',str(output/'video-test')],
             [str(output/'video-test')] ]
for index, command in enumerate(commands):
    log = output/f'{index}.log'
    with log.open('w') as stream:
        result = subprocess.run(command, stdout=stream, stderr=subprocess.STDOUT, timeout=120)
    if result.returncode:
        raise SystemExit('SDL public API test failed: '+str(log))
print((output/'3.log').read_text(), end='')
print('Artifacts: '+str(output))

#!/usr/bin/env python3
"""Run on a build runner: exercise the real backend callbacks with HDA and USB PCM fixtures."""
from pathlib import Path
import shutil
import subprocess
import time

root = Path(__file__).resolve().parents[2]
output = root/'target/sdl-audio-tests'/str(time.time_ns())
driver = output/'audio/aluminos'
driver.mkdir(parents=True)
shutil.copyfile(root/'personality/sdl/SDL_aluminosaudio.c', driver/'SDL_aluminosaudio.c')
shutil.copyfile(root/'personality/sdl/fixtures/SDL_sysaudio.h', output/'audio/SDL_sysaudio.h')
command = ['cc', '-std=c11', '-Wall', '-Wextra', '-Werror', '-g',
           '-I'+str(root/'personality/sdl/fixtures'),
           '-I'+str(root/'toolchains/cxx/current/services'),
           str(driver/'SDL_aluminosaudio.c'), str(root/'personality/sdl/audio-test.c'),
           '-o', str(output/'audio-test')]
subprocess.run(command, check=True)
subprocess.run([str(output/'audio-test')], check=True, timeout=5)

#!/usr/bin/env python3
"""Build and exercise Mesa's host shader generators (not a guest Vulkan driver)."""
import argparse
import json
import os
import shlex
from pathlib import Path
import subprocess
import sys

from check_rust import cached_archive
from prepare import prepare


def run(work):
    work.mkdir(parents=True, exist_ok=True)
    pin = json.loads(Path(__file__).with_name('sources.json').read_text())['mesa']
    archive = cached_archive(work, 'mesa', pin)
    source = work / 'host-source'
    if not source.exists():
        prepare(archive, source, pin)
    if json.loads((source / 'aluminos-source.json').read_text()) != pin:
        raise ValueError('host source does not match pinned Mesa')
    python_root = work / 'host-python'
    python = python_root / 'bin/python3'
    if not python.exists():
        subprocess.run([sys.executable, '-m', 'venv', '--system-site-packages', str(python_root)], check=True)
    requirements = Path(__file__).with_name('host-requirements.txt')
    receipt = python_root / 'requirements.txt'
    if not receipt.exists() or receipt.read_bytes() != requirements.read_bytes():
        subprocess.run([str(python), '-m', 'pip', 'install', '-r', str(requirements)], check=True)
        receipt.write_bytes(requirements.read_bytes())
    env = dict(os.environ, PATH=str(python_root / 'bin') + os.pathsep + os.environ['PATH'])
    build = work / 'host-build'
    if not (build / 'build.ninja').exists():
        subprocess.run([str(python), '-m', 'mesonbuild.mesonmain', 'setup', str(build), str(source),
                        '-Dgallium-drivers=', '-Dvulkan-drivers=', '-Dplatforms=',
                        '-Dglx=disabled', '-Degl=disabled', '-Dopengl=false', '-Dgles1=disabled',
                        '-Dgles2=disabled', '-Dgbm=disabled', '-Dbuild-tests=false',
                        '-Dmesa-clc=enabled', '-Dinstall-mesa-clc=true', '-Dllvm=enabled',
                        '-Dshared-llvm=enabled', '--buildtype=release', '--wrap-mode=nodownload'], env=env, check=True)
    subprocess.run(['ninja', '-C', str(build), '-j4', 'src/compiler/clc/mesa_clc',
                    'src/compiler/spirv/vtn_bindgen2'], env=env, check=True)
    test = work / 'host-generator-test'
    test.mkdir(exist_ok=True)
    fixture = Path(__file__).with_name('fixtures') / 'fill.cl'
    spirv = test / 'fill.spv'
    subprocess.run([str(build / 'src/compiler/clc/mesa_clc'), '-o', str(spirv), str(fixture), '--'], env=env, check=True)
    subprocess.run(['spirv-val', str(spirv)], env=env, check=True)
    subprocess.run([str(build / 'src/compiler/spirv/vtn_bindgen2'), str(spirv),
                    str(test / 'fill.cpp'), str(test / 'fill.h')], env=env, check=True)
    if 'nvk_port_fill' not in (test / 'fill.h').read_text():
        raise ValueError('shader binding absent from generated header')
    commands = json.loads((build / 'compile_commands.json').read_text())
    entry = next(item for item in commands if item['file'].endswith('/clc_helpers.cpp'))
    command = entry.get('arguments') or shlex.split(entry['command'])
    command[command.index('-o') + 1] = str(test / 'fill.o')
    command[command.index('-c') + 1] = str(test / 'fill.cpp')
    subprocess.run(command, cwd=entry['directory'], env=env, check=True)
    print('Mesa host generators: CL compiled, SPIR-V validated, NIR bindings compiled.', flush=True)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--work', type=Path, required=True)
    run(parser.parse_args().work.resolve())

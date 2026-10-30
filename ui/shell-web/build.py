#!/usr/bin/env python3
"""Build shell assets outside the source tree; npm dependencies remain ignored."""
from pathlib import Path
import shutil
import subprocess

source = Path(__file__).resolve().parent
root = source.parents[1]
work = root / 'target/shell-web/project'
work.mkdir(parents=True, exist_ok=True)
for name in ('package.json', 'package-lock.json', 'tsconfig.json', 'vite.config.ts', 'index.html'):
    shutil.copyfile(source / name, work / name)
for name in ('src', 'tests'):
    if (work / name).exists():
        shutil.rmtree(work / name)
    shutil.copytree(source / name, work / name)
subprocess.run(['npm', 'ci', '--ignore-scripts', '--no-audit', '--no-fund'], cwd=work, check=True)
for command in (['npm', 'run', 'check'], ['npm', 'test'], ['npm', 'run', 'build', '--', '--outDir', '../dist'], ['npm', 'run', 'test:dom']):
    subprocess.run(command, cwd=work, check=True)

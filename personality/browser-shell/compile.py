#!/usr/bin/env python3
"""Compile additive UI-only sources with a read-only ARM closure's exact flags."""
import argparse
import json
from pathlib import Path
import shlex
import subprocess

parser=argparse.ArgumentParser()
parser.add_argument('compile_commands',type=Path)
parser.add_argument('output',type=Path)
parser.add_argument('--input-probe',action='store_true')
args=parser.parse_args()
entry=next(e for e in json.loads(args.compile_commands.read_text()) if e['file'].endswith('/AluminOSBrowser/NativeView.cpp'))
flags=shlex.split(entry['command'])
if '--target=aarch64-unknown-aluminos' not in flags:
    raise SystemExit('ARM closure required')
source=Path(__file__).resolve().parent
output=args.output.resolve()
if not any(part in ('target','artifacts') for part in output.parts):
    raise SystemExit('generated output requires target/ or artifacts/')
output.mkdir(parents=True,exist_ok=True)
for name in ('ShellView','Bindings','Embedding','NativeBridge'):
    command=flags[:]
    if args.input_probe:command.insert(command.index('-c'),'-DALUMINOS_SHELL_INPUT_PROBE')
    command[command.index('-o')+1]=str(output/(name+'.o'))
    command[command.index('-c')+1]=str(source/(name+'.cpp'))
    print(shlex.join(command),flush=True)
    subprocess.run(command,cwd=entry['directory'],check=True)

#!/usr/bin/env python3
"""Build pinned current Skia Ganesh/Vulkan with the existing native ABI profile."""
import argparse
import ast
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import socket
import subprocess
import sys
import time

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parents[1] / 'mesa'))
from build_skia import profile
from build_target import verify_machines
spec = importlib.util.spec_from_file_location('native_rust_build', HERE/'build-rust.py')
native_rust_build = importlib.util.module_from_spec(spec)
spec.loader.exec_module(native_rust_build)
write_generated = native_rust_build.write_generated


def compiler_arguments(path):
    assignments = [node for node in ast.parse(path.read_text()).body
                   if isinstance(node, ast.Assign) and any(isinstance(t, ast.Name) and t.id == 'a' for t in node.targets)]
    if len(assignments) != 1:
        raise ValueError('Expected one literal compiler argument vector')
    args = ast.literal_eval(assignments[0].value)
    if not isinstance(args, list) or not all(isinstance(v, str) for v in args):
        raise ValueError('Invalid compiler arguments')
    return args


def main():
    if socket.gethostname().split('.')[0] != 'spark-a862':
        raise SystemExit('Build on Spark 2')
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ('sources', 'sdk', 'baseline-sdk', 'work'):
        parser.add_argument('--' + name, type=Path, required=True)
    args = parser.parse_args()
    source, sdk, baseline, work = (getattr(args, key).resolve() for key in ('sources', 'sdk', 'baseline_sdk', 'work'))
    source = source / 'skia'
    work.mkdir(parents=True, exist_ok=True)
    original = baseline / 'build/x86_64-skia-fonts/args.gn'
    values = profile(original.read_text())
    def relocate(value):
        if isinstance(value, str): return value.replace(str(baseline), str(sdk))
        if isinstance(value, list): return [relocate(v) for v in value]
        return value
    values = {key: relocate(value) for key, value in values.items()}
    for key in ('cc', 'cxx'):
        compiler = compiler_arguments(baseline / 'build/x86_64-skia-fonts' / ('c-driver' if key == 'cc' else 'cxx-driver'))
        compiler = relocate(compiler)
        wrapper = work / (key + '-driver')
        text = '#!/usr/bin/python3\nimport os,sys\na=' + repr(compiler) + '\nos.execv(a[0],a+sys.argv[1:])\n'
        write_generated(wrapper, text, 0o755)
        values[key] = str(wrapper)
    values['skia_use_partition_alloc'] = False
    write_generated(work / 'args.gn', ''.join(f'{key} = {json.dumps(value)}\n' for key, value in values.items()))
    env = dict(os.environ, LD_LIBRARY_PATH=str(sdk/'host/usr/lib/aarch64-linux-gnu'), PYTHONPATH=str(sdk/'host/python'))
    env['PATH'] = str(sdk/'host/python/bin') + ':' + env.get('PATH', '')
    for key in ('CPATH', 'C_INCLUDE_PATH', 'CPLUS_INCLUDE_PATH', 'LIBRARY_PATH', 'CFLAGS', 'CXXFLAGS', 'CPPFLAGS', 'LDFLAGS'):
        env.pop(key, None)
    commands = [[str(sdk/'host-browser/bin/gn'), 'gen', str(work), '--fail-on-unused-args'],
                [str(sdk/'host/python/bin/ninja'), '-C', str(work), '-j', '8', 'skia']]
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
        verify_machines(output(llvm/'llvm-readelf', '-h', archive), len(members))
        if 'GrDirectContexts::MakeVulkan(' not in output(llvm/'llvm-nm', '--defined-only', '--demangle', archive):
            raise ValueError('Missing actual Ganesh Vulkan implementation')
        receipt.update(archive=str(archive), archive_sha256=hashlib.sha256(archive.read_bytes()).hexdigest(), members=len(members))
    receipt['exit_code'] = code
    path = work / (stamp + '.json')
    path.write_text(json.dumps(receipt, indent=2) + '\n')
    print(json.dumps({'receipt': str(path), 'exit_code': code}), flush=True)
    raise SystemExit(code)


if __name__ == '__main__': main()

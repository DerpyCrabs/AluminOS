"""Build only the pinned native compositor member, outside the preserved SDK."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import shlex
import subprocess
import sys
sys.dont_write_bytecode = True
HERE = Path(__file__).resolve().parent
SOURCE = '05fc3cd5e6b70f2c6435ffdf56235609ed89095082b6908c06db0cdcf54042a3'
DATABASE = '8c379556e3fe4ddc9bb50d994d832a377e8eeaec0a9bad6320f4b85a62c038a9'
COMPILER = '4060e277c6c20c389669d58a15505ba6e663c358020a0a32700a63b9169173c1'
RELATIVE = 'Libraries/LibWeb/HTML/RenderingThread.cpp'


def sha(path):
    with Path(path).open('rb') as stream:
        return hashlib.file_digest(stream, 'sha256').hexdigest()


def record(path, value):
    path.write_text(json.dumps(value, indent=2) + '\n')


def compile_member(sdk, output):
    if output.exists() or output.is_relative_to(sdk):
        raise ValueError('new external build directory required')
    source = sdk / 'native-source/ladybird' / RELATIVE
    database = sdk / 'build/aarch64-browser/compile_commands.json'
    if sha(source) != SOURCE or sha(database) != DATABASE:
        raise ValueError('pinned source and compile database required')
    rows = [r for r in json.loads(database.read_text()) if r['file'].endswith('/' + RELATIVE)]
    if len(rows) != 1:
        raise ValueError('exactly one renderer command required')
    row = rows[0]
    original = shlex.split(row['command'])
    compiler = sdk / 'host/usr/lib/llvm-19/bin/clang++'
    if original[0] != str(compiler) or sha(compiler) != COMPILER:
        raise ValueError('pinned compiler required')
    if [f for f in original if f.startswith('--target=')] != ['--target=aarch64-unknown-aluminos']:
        raise ValueError('ARM native target required')
    if not all(f in original for f in ('-ffreestanding', '-march=armv8-a', '-mtp=el1', '-mno-outline-atomics', '-DALUMINOS_NATIVE_SURFACES=1')):
        raise ValueError('native surface and ARM ABI flags required')
    if original.count('-c') != 1 or original.count('-o') != 1:
        raise ValueError('one input and output required')
    output.mkdir(parents=True)
    patched = output / 'RenderingThread.cpp'
    patched.write_bytes((HERE / patched.name).read_bytes())
    (output / 'original.cpp').write_bytes(source.read_bytes())
    obj = output / 'RenderingThread.cpp.o'
    args = original.copy()
    args[args.index('-c') + 1] = str(patched)
    args[args.index('-o') + 1] = str(obj)
    record(output / 'original-command.json', original)
    record(output / 'command.json', args)
    env = dict(os.environ, LD_LIBRARY_PATH=str(sdk / 'host/usr/lib/aarch64-linux-gnu'))
    for key in ('CPATH', 'C_INCLUDE_PATH', 'CPLUS_INCLUDE_PATH', 'LIBRARY_PATH'):
        env.pop(key, None)
    with (output / 'compile.log').open('wb') as log:
        subprocess.run(args, cwd=row['directory'], env=env, stdout=log, stderr=subprocess.STDOUT, check=True)
    data = obj.read_bytes()
    if data[:6] != b'\x7fELF\x02\x01' or data[16:20] != b'\x01\x00\xb7\x00':
        raise ValueError('AArch64 relocatable object required')
    record(output / 'provenance.json', dict(architecture='aarch64', archive='liblagom-web.a',
        member=obj.name, original_source_sha256=SOURCE, source_sha256=sha(patched),
        object_sha256=sha(obj), compiler_sha256=COMPILER, database_sha256=DATABASE,
        command_sha256=sha(output / 'command.json'), recipe_sha256=sha(__file__),
        original_unchanged=sha(source) == SOURCE))


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('sdk', type=Path)
    parser.add_argument('output', type=Path)
    args = parser.parse_args()
    compile_member(args.sdk.resolve(strict=True), args.output.resolve())

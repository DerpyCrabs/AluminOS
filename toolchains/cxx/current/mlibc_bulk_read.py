"""Require the SDK-wide stream correction; never replace one ABI consumer."""
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import platform
from target import architecture

HERE = Path(__file__).resolve().parent
PATCH = HERE / 'mlibc-bulk-read.patch'

def sha(path):
    return hashlib.sha256(Path(path).read_bytes()).hexdigest()

def patch_command(source, patch, *options):
    return subprocess.run(['patch', '--batch', '--fuzz=0', '-p1', '-i', str(patch), *options],
                          cwd=source, capture_output=True)

def remove_prepared(entry):
    """Remove our last applied layer before the base runtime recipe runs."""
    entry=Path(entry).resolve(); applied=entry/'build/mlibc-stream.patch'
    if applied.exists():
        result=patch_command(entry/'native-source/mlibc',applied,'--reverse')
        if result.returncode: raise RuntimeError(result.stdout.decode()+result.stderr.decode())
        applied.unlink()

def prepare_stream(entry):
    entry=Path(entry).resolve(); source=entry/'native-source/mlibc'
    applied=entry/'build/mlibc-stream.patch'
    if applied.exists() and applied.read_bytes()==PATCH.read_bytes():
        if patch_command(source,applied,'--dry-run','--reverse').returncode:
            raise RuntimeError('prepared mlibc stream sources changed outside their recipe')
        return
    remove_prepared(entry)
    applied.parent.mkdir(parents=True,exist_ok=True)
    shutil.copyfile(source/'options/ansi/generic/file-io.cpp',entry/'build/mlibc-stream-control.cpp')
    result=patch_command(source,PATCH,'--forward')
    if result.returncode: raise RuntimeError(result.stdout.decode()+result.stderr.decode())
    shutil.copyfile(PATCH,applied)

def ensure_sdk(entry):
    """Update the ordinary SDK dependency graph, including every vtable user."""
    entry=Path(entry).resolve(); prepare_stream(entry)
    env=dict(os.environ,PYTHONPATH=str(entry/'host/python'))
    env['PATH']=str(entry/'host/python/bin')+os.pathsep+env.get('PATH', '')
    compiler=entry/'host/usr/lib/llvm-19/bin/clang++'
    env['LD_LIBRARY_PATH']=str(entry/f'host/usr/lib/{platform.machine()}-linux-gnu')
    subprocess.run(['ninja','-C',str(entry/f'build/{architecture()}-libc'),'-j','8','libc.a'],env=env,check=True)
    files=[PATCH,entry/'native-source/mlibc/options/ansi/generic/file-io.cpp',
           entry/'native-source/mlibc/options/ansi/include/mlibc/file-io.hpp',
           entry/f'build/{architecture()}-libc/libc.a',HERE/'test_mlibc_bulk_read.py',HERE/'test-mlibc-bulk-read.cpp',HERE/'test_mlibc_semaphore.py',
           entry/'native-source/mlibc/options/posix/generic/semaphore.cpp']
    identity={str(p):sha(p) for p in files}
    receipt=entry/'build/mlibc-stream.json'
    old=json.loads(receipt.read_text()) if receipt.exists() else {}
    if old!=identity:
        receipt.unlink(missing_ok=True)
        subprocess.run([sys.executable,str(HERE/'test_mlibc_bulk_read.py'),
            '--source',str(entry/'build/mlibc-stream-control.cpp'),'--corrected',str(files[1]),
            '--output',str(entry/'build/mlibc-stream-tests'),'--compiler',str(compiler)],env=env,check=True)
        subprocess.run([sys.executable,str(HERE/'test_mlibc_semaphore.py'),str(files[-1]),
                        str(entry/'build/mlibc-stream-tests'),str(compiler)],env=env,check=True)
        shutil.copyfile(files[3],entry/f'sysroots/{architecture()}/usr/lib/libc.a')
        receipt.write_text(json.dumps(identity,indent=2)+'\n')

def derive(archive, entry, output, frg_include):
    archive, entry, output = map(Path, (archive, entry, output))
    source = entry / 'native-source/mlibc'
    result = subprocess.run(['patch', '--batch', '--fuzz=0', '-p1', '--dry-run',
        '--reverse', '-i', str(PATCH)], cwd=source, capture_output=True)
    if result.returncode:
        raise RuntimeError('Rebuild the complete SDK via bootstrap_sdk.py: stream ABI correction missing')
    receipt=entry/'build/mlibc-stream.json'
    if not receipt.exists() or any(not Path(p).is_file() or sha(p)!=digest
                                   for p,digest in json.loads(receipt.read_text()).items()):
        raise RuntimeError('SDK stream sources/archive have not completed their build and behavioral checks')
    output.mkdir(parents=True, exist_ok=True)
    manifest = output / 'mlibc-bulk-read.json'
    manifest.write_text(json.dumps(dict(schema=2, integration='SDK source preparation; all libc consumers',
        patch_sha256=sha(PATCH), archive_sha256=sha(archive)), indent=2) + '\n')
    return archive, manifest

#!/usr/bin/env python3
"""Prepare clean pinned sources only. No configure, compiler, archive or link calls.

Run on Spark2 with a reviewable repository snapshot and an absent absolute output:
  python3 toolchains/cxx/arm-browser/derivative15/recipe/prepare-sources.py /NEW/PATH
This source preparation is deliberately NOT a full-closure build-readiness claim.
"""
import hashlib, json, os, shutil, socket, subprocess, sys
from pathlib import Path

here = Path(__file__).resolve().parent.parent
repo = here.parents[3]
out = Path(sys.argv[1])
def sha(p):
    with p.open('rb') as f: return hashlib.file_digest(f, 'sha256').hexdigest()
def require(ok, message):
    if not ok: raise SystemExit(message)
require(socket.gethostname().split('.')[0] == 'spark-a862', 'Spark2 only')
require(out.is_absolute() and not any(c.isspace() for c in str(out)), 'absolute whitespace-free output required')
require(not out.exists() and not out.is_symlink(), 'output must not exist')
protected = [repo, Path('/home/crab/Projects/AluminOS-cxx-entry'), Path('/home/crab/Projects/AluminOS-cxx-arm')]
require(not any(out.resolve().is_relative_to(p.resolve()) for p in protected), 'output must be outside historical/source workspaces')
pins = json.loads((here/'recipe-inputs.json').read_text())
for name, digest in pins.items():
    require(sha(repo/name) == digest, 'recipe input changed: '+name)
out.mkdir(parents=True)
# Reuse only authenticated download bytes, never configured or dirty sources.
# Each preparation script verifies these pins again before extraction.
cache = Path('/home/crab/Projects/AluminOS-cxx-entry/downloads')
downloads = out/'work/downloads'
downloads.mkdir(parents=True)
for lock in ('artifacts.lock', 'native-artifacts.lock', 'runtime-artifacts.lock',
             'browser-artifacts.lock', 'web-cpu-artifacts.lock'):
    for line in (repo/'toolchains/cxx'/lock).read_text().splitlines():
        if not line or line.startswith('#'): continue
        fields = line.split()
        digest, name = fields[0], fields[-2]
        cached = cache/name
        if cached.is_file():
            require(sha(cached) == digest, 'cached download differs from pin: '+name)
            shutil.copyfile(cached, downloads/name)
# Snapshot only reviewed recipe material; the existing source trees are never read.
snapshot = out/'recipe-snapshot'
for name in pins:
    src = repo/name; dest = snapshot/name
    dest.parent.mkdir(parents=True, exist_ok=True); shutil.copyfile(src, dest)
env = dict(os.environ, CXX_WORK=str(out/'work'), ALUMINOS_BROWSER_SOURCE='arm-derivative14')
for name in ('CPATH','C_INCLUDE_PATH','CPLUS_INCLUDE_PATH','LIBRARY_PATH'):
    env.pop(name, None)
scripts = snapshot/'toolchains/cxx'
# These scripts authenticate downloads against the snapshotted SHA256 locks,
# extract pristine trees and apply exact no-fuzz recorded patches. No build.
for name in ('runtime-prepare.py', 'web-cpu-prepare.py'):
    with (out/(name+'.log')).open('w') as log:
        subprocess.run([sys.executable, str(scripts/name)], env=env, check=True, stdout=log, stderr=subprocess.STDOUT)
w = out/'work'; ladybird = w/'native-source/ladybird'
def patch(name):
    subprocess.run(['patch','--directory',str(ladybird),'-p1','--batch','--fuzz=0','--forward','-i',str(scripts/'arm-browser'/name)], check=True)
for name in ('native-edit-notifications.patch','anonymous-buffer.patch'): patch(name)
# Adapter14 contains wake06 and surface14. FontPlugin09 remains separate.
for p in (scripts/'arm-browser/derivative14/source').rglob('*'):
    if p.is_file():
        target=ladybird/p.relative_to(scripts/'arm-browser/derivative14/source')
        target.parent.mkdir(parents=True,exist_ok=True);shutil.copyfile(p,target)
shutil.copyfile(scripts/'arm-browser/derivative09/source/FontPlugin.cpp',ladybird/'Libraries/LibWebView/Plugins/FontPlugin.cpp')
# Retain derivative14's exact three source-level feature selections. Applying
# this directory property only to named TUs keeps host generators unaffected.
for relative, names in (
    ('Libraries/LibWeb/CMakeLists.txt', ['HTML/RenderingThread.cpp', 'Painting/BackingStoreManager.cpp']),
    ('Libraries/LibWebView/CMakeLists.txt', ['../AluminOSBrowser/NativeView.cpp']),
):
    cmake = ladybird/relative
    definitions = 'if(CMAKE_SYSTEM_NAME STREQUAL "AluminOS")\n'
    for name in names:
        definitions += '  set_property(SOURCE "'+name+'" APPEND PROPERTY COMPILE_DEFINITIONS ALUMINOS_NATIVE_SURFACES=1)\n'
    # Native CMake branches return early; definitions must precede them.
    cmake.write_text(definitions+'endif()\n'+cmake.read_text())
entry=w/'entry';entry.mkdir()
for name in ('entry.cpp','entry.h'): shutil.copyfile(scripts/'arm-browser/derivative10/source'/name,entry/name)
# Keep allocator include precedence explicit; applying it globally is a later
# configuration operation, not silently replacing every unrelated header.
shutil.copytree(scripts/'arm-browser/derivative13/source',w/'accepted-allocator-overlay')
shutil.copyfile(w/'accepted-allocator-overlay/Heap.cpp',ladybird/'Libraries/LibGC/Heap.cpp')
shutil.copyfile(w/'accepted-allocator-overlay/allocator.cpp',w/'native-source/mlibc/options/internal/generic/allocator.cpp')
for rel in ('libc-sysdeps','libc-include'):
    shutil.copytree(scripts/'arm-browser'/rel,w/('accepted-'+rel))
files={str(p.relative_to(out)):sha(p) for p in out.rglob('*') if p.is_file()}
(out/'preparation-manifest.json').write_text(json.dumps(dict(stage='sources-only',files=files,full_closure_ready=False,configuration_blockers=json.loads((here/'inventory.json').read_text())['blockers']),indent=2)+'\n')
print(out/'preparation-manifest.json')

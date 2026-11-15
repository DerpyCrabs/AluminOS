#!/usr/bin/env python3
"""The complete Mind build and its single published boot image."""
import hashlib
import json
import os
import shutil
from pathlib import Path
import subprocess
import sys
import time
from build_stage import content_digest, stage

ROOT = Path(__file__).resolve().parents[1]

def run(argv, env=None):
    lines=[]
    with subprocess.Popen(argv,cwd=ROOT,env=env,stdout=subprocess.PIPE,stderr=subprocess.STDOUT,text=True) as child:
        for line in child.stdout:
            print(line,end='',flush=True);lines.append(line)
        if child.wait():raise subprocess.CalledProcessError(child.returncode,argv)
    return ''.join(lines)

def digest_tree(directory):
    # Reuse file contents across FAT renames and publications. Metadata is local
    # build state (as with Cargo/Ninja), while the published manifest stays SHA256.
    cache_path=ROOT/'target/system/mind/content-digests.json'
    cache=json.loads(cache_path.read_text()) if cache_path.exists() else {}
    before=len(cache)
    result={str(p.relative_to(directory)):content_digest(p,cache)
            for p in sorted(directory.rglob('*')) if p.is_file()}
    if len(cache)!=before:write_json(cache_path,cache)
    return result

def write_json(path,value):
    path.parent.mkdir(parents=True,exist_ok=True)
    pending=path.with_suffix('.pending')
    pending.write_text(json.dumps(value,indent=2)+'\n');pending.replace(path)

def build():
    cache=ROOT/'target/system/mind/stages'
    cxx=ROOT/'toolchains/cxx'
    sdk=ROOT/'target/current-sdk'
    sdk_sources=[cxx/name for name in (
        'artifacts.lock','native-artifacts.lock','native.sh','native-prepare.py',
        'runtime.sh','runtime-prepare.py','current/bootstrap_sdk.py',
        'current/sdk_dependencies.py','current/host-sources.lock',
        'current/dependencies.lock')]
    # Recipes outside current/ also contain SDK patches and compiler drivers.
    sdk_sources += [p for p in cxx.iterdir()
                    if p.name not in ('current','__pycache__') and p not in sdk_sources]
    sdk_sources += [ROOT/'personality/libc/include', ROOT/'personality/libc/sysdeps',
                    ROOT/'personality/libc/patches']
    sdk_command=['python3','toolchains/cxx/current/bootstrap_sdk.py']
    def sdk_artifacts(_):
        # The stream stage owns libc.a. Updating it must not invalidate the
        # independent LLVM/ICU/dependency bootstrap on the next build.
        public=[p for p in (sdk/'sysroots').rglob('*') if p.is_file() and p.name!='libc.a']
        return [sdk/'bootstrap-runtime.complete',sdk/'host',sdk/'host-browser',sdk/'link-driver',*public]
    stage(cache/'sdk.json', sdk_sources,
          lambda: run(sdk_command) and 'ready',
          sdk_artifacts, dependency=sdk_command)
    sys.path.insert(0,str(cxx/'current'))
    from mlibc_bulk_read import ensure_sdk
    ensure_sdk(sdk)
    # Source and artifact identities make unchanged frontend work incremental.
    shell=ROOT/'ui/shell-web';assets=ROOT/'target/shell-web/dist'
    receipt=ROOT/'target/shell-web/build.json'
    inputs=digest_tree(shell)
    previous=json.loads(receipt.read_text()) if receipt.exists() else {}
    if previous.get('inputs')!=inputs or not assets.is_dir() or previous.get('outputs')!=digest_tree(assets):
        run(['python3',str(shell/'build.py')])
        write_json(receipt,dict(inputs=inputs,outputs=digest_tree(assets)))
    application_command=['python3','toolchains/cxx/current/rebuild-engine.py','--desktop']
    def applications():
        output=run(application_command)
        return next(line for line in reversed(output.splitlines()) if '/manifest.json@' in line)
    selector=stage(cache/'applications.json',
        [cxx,ROOT/'toolchains/sdl',ROOT/'toolchains/vkquake',
         ROOT/'personality/libc/bridge',ROOT/'personality/libc/runtime/bridge',
         ROOT/'personality/libc/include',ROOT/'personality/libc/sysdeps',
         ROOT/'personality/browser-shell',ROOT/'scripts/build_stage.py'],
        applications,lambda value: [Path(value.rsplit('@',1)[0]).parent],
        dependency=dict(command=application_command,
            sdk=hashlib.sha256((cache/'sdk.json').read_bytes()).hexdigest(),
            streams=hashlib.sha256((sdk/'build/mlibc-stream.json').read_bytes()).hexdigest()),
        # Freezing admits the built closure for the kernel; it does not produce
        # C++ archives. Its own stage tracks these consumer-only recipes.
        ignored_sources=[cxx/'current/freeze.py',cxx/'current/test_freeze.py'])
    environment=dict(os.environ)
    # Private component interfaces; users select the machine, not its parts.
    environment.update(ALUMINOS_CURRENT_ENGINE=selector,
        ALUMINOS_SHELL_ASSETS=str(assets))
    output=run(['cargo','+nightly-2026-10-26','xtask','build','--machine','mind'],environment)
    fat=Path(next(line.removeprefix('FAT directory: ') for line in reversed(output.splitlines()) if line.startswith('FAT directory: ')))
    receipt=dict(fat=str(fat),files=digest_tree(fat))
    write_json(ROOT/'target/system/mind/build.json',receipt)
    publish_build(fat,receipt)

def publish_build(fat,receipt):
    # Same-filesystem rename: no network relay or second FAT payload copy.
    stage=ROOT/'target/system/mind'/('incoming-'+str(time.time_ns()))
    stage.mkdir(parents=True)
    fat.rename(stage/'fat')
    write_json(stage/'build.json',receipt)
    publish(stage)


def publish(stage):
    stage=stage.resolve();destination=ROOT/'target/system/mind';destination.mkdir(parents=True,exist_ok=True)
    receipt=json.loads((stage/'build.json').read_text())
    if digest_tree(stage/'fat')!=receipt['files']:raise ValueError('incomplete transferred machine image')
    current=destination/'fat'
    if current.is_dir() and digest_tree(current)==receipt['files']:
        # Keep the authenticated receipt but do not retain a duplicate image.
        write_json(destination/'build.json',receipt)
        shutil.rmtree(stage)
        print('Mind image unchanged: '+str(current),flush=True)
        return
    generation=destination/'generations'/str(time.time_ns())
    generation.parent.mkdir(parents=True,exist_ok=True)
    stage.rename(generation)
    if current.exists() and not current.is_symlink():
        current.rename(destination/'generations'/('previous-'+str(time.time_ns())))
    link=destination/'fat.pending';link.unlink(missing_ok=True)
    link.symlink_to(generation/'fat',target_is_directory=True);link.replace(current)
    print('Published Mind image: '+str(current),flush=True)

if __name__=='__main__':
    if sys.argv[1:]==['build']:build()
    elif len(sys.argv)==3 and sys.argv[1]=='publish':publish(Path(sys.argv[2]))
    else:raise SystemExit('machine.py build | publish STAGED_DIRECTORY')

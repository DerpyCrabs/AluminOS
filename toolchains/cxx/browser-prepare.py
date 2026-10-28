#!/usr/bin/env python3
"""Verify/extract bounded pinned dependencies; preserve edited source trees."""
import hashlib, os, shutil, socket, subprocess, tarfile, tempfile
from pathlib import Path
if socket.gethostname().split('.')[0] != 'spark-a862':
    raise SystemExit('Use Spark 2 only')
here = Path(__file__).resolve().parent
work = Path(os.environ.get('CXX_WORK', str(Path.home()/'Projects/AluminOS-cxx-entry')))
for line in (here/'browser-artifacts.lock').read_text().splitlines():
    if not line or line.startswith('#'): continue
    digest, name, url = line.split()
    archive = work/'downloads'/name
    if not archive.exists():
        partial = archive.with_suffix(archive.suffix+'.partial')
        subprocess.run(['curl','-fL','--proto','=https','--proto-redir','=https',
                        '--max-time','180','--max-filesize','100000000',url,'-o',str(partial)],check=True)
        partial.rename(archive)
    if hashlib.file_digest(archive.open('rb'),'sha256').hexdigest() != digest:
        raise SystemExit('Hash mismatch: '+name)
    if name == 'publicsuffix.dat':
        dest = work/'browser-data/PublicSuffix'
        dest.mkdir(parents=True, exist_ok=True)
        shutil.copy2(archive, dest/'public_suffix_list.dat')
        continue
    dest = work/'native-source'/name.split('-')[0]
    if not dest.exists():
        with tempfile.TemporaryDirectory(dir=work/'native-source') as tmp:
            with tarfile.open(archive) as tar:
                top = tar.getmembers()[0].name.split('/')[0]
                tar.extractall(tmp,filter='data')
            if name.startswith('gn-'):
                shutil.copytree(tmp,dest)
            else:
                shutil.move(str(Path(tmp)/top),dest)
    print(name+': SHA256 verified; existing trees preserved',flush=True)

port = here.parents[1]/'personality/libc'
def apply(tree, patch):
    cmd = ['patch','--batch','--fuzz=0','-p1','-i',str(patch)]
    if subprocess.run(cmd+['--dry-run','--reverse','--force'],cwd=tree,capture_output=True).returncode == 0:
        return
    if subprocess.run(cmd+['--dry-run','--forward'],cwd=tree,capture_output=True).returncode != 0:
        raise SystemExit('Unexpected patch state: '+str(patch))
    subprocess.run(cmd+['--forward'],cwd=tree,check=True)
apply(work/'native-source/icu',port/'patches/icu-aluminos.patch')
# The CPU patch overlaps the earlier engine CMake branch. Verify its reverse
# first so repeat preparation never reapplies the older patch over that branch.
cpu_patch=port/'patches/ladybird-webgl-cpu.patch'
native_patch=port/'patches/ladybird-native-bindings.patch'
# --force prevents GNU patch from silently undoing -R when the forward patch
# applies to a pristine tree. Such auto-detection is not evidence of application.
native_applied=native_patch.exists() and subprocess.run(['patch','--batch','--force','--fuzz=0','-p1','-i',str(native_patch),'--dry-run','--reverse'],cwd=work/'native-source/ladybird',capture_output=True).returncode == 0
cpu_applied=subprocess.run(['patch','--batch','--force','--fuzz=0','-p1','-i',str(cpu_patch),'--dry-run','--reverse'],cwd=work/'native-source/ladybird',capture_output=True).returncode == 0
if not cpu_applied and not native_applied:
    apply(work/'native-source/ladybird',port/'patches/ladybird-engine.patch')
# Combined exact diff of Ladybird's has-set-double/stdc-iec-559/install-pc patches.
apply(work/'native-source/libtommath',port/'patches/libtommath-aluminos.patch')
apply(work/'native-source/llvm/libcxx',port/'patches/libcxx-aluminos-locale.patch')
apply(work/'native-source/openssl',port/'patches/openssl-aluminos.patch')
apply(work/'native-source/zlib',port/'patches/zlib-aluminos.patch')
apply(work/'native-source/skia',port/'patches/skia-aluminos.patch')
# Exact baseline vcpkg compatibility patch required by this Ladybird revision.
apply(work/'native-source/skia',port/'patches/skia-path-edit.patch')
apply(work/'native-source/skia',port/'patches/skia-debug-aluminos.patch')
apply(work/'native-source/sdl',port/'patches/sdl-aluminos.patch')

if not native_applied:
    apply(work/'native-source/ladybird',port/'patches/ladybird-webgl-cpu.patch')
    apply(work/'native-source/ladybird',native_patch)
adapter = os.environ.get('ALUMINOS_BROWSER_SOURCE', 'current')
if adapter == 'arm-derivative14':
    # Explicit accepted ARM source lineage; do not mix later shared-adapter
    # edits or historical quit-layer pins into the native-surface derivative.
    shutil.copytree(here/'arm-browser/derivative14/source/Libraries/AluminOSBrowser',
                    work/'native-source/ladybird/Libraries/AluminOSBrowser',dirs_exist_ok=True)
elif adapter == 'current':
    shutil.copytree(port/'browser',work/'native-source/ladybird/Libraries/AluminOSBrowser',dirs_exist_ok=True)
    subprocess.run(['python3',str(here/'browser-quit/apply.py'),str(work/'native-source/ladybird')],check=True)
else:
    raise SystemExit('Unknown ALUMINOS_BROWSER_SOURCE')
subprocess.run(['python3',str(here/'clone-codec.py')],check=True)

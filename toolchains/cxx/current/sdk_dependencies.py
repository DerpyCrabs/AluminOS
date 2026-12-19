"""Pinned source preparation and incremental dependency continuation for the native SDK."""
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import tarfile
import tempfile
import zipfile
import platform
from target import architecture


def prepare(here, sdk, run):
    entries = []
    for line in (here/'current/sdk.lock').read_text().splitlines():
        digest, name, url = line.split()
        entries.append((name.split('-')[0].split('.')[0], digest, name, url))
    for line in (here/'artifacts.lock').read_text().splitlines():
        fields = line.split()
        if len(fields) == 4 and fields[2].startswith('meson-'):
            entries.append(('meson', fields[0], fields[2], fields[3]))
    for key, digest, name, url in entries:
        archive = sdk / 'downloads' / name
        if not archive.exists():
            partial = archive.with_suffix('.partial')
            run('curl', '-fL', '--retry', '3', '--proto', '=https', '--proto-redir', '=https', '-o', partial, url)
            partial.rename(archive)
        with archive.open('rb') as stream:
            if hashlib.file_digest(stream, 'sha256').hexdigest() != digest:
                raise SystemExit(f'Hash mismatch: {archive}')
        dest = sdk / ('host/python' if key == 'meson' else 'native-source/' + key)
        stamp = dest / '.sdk-source-sha256'
        if stamp.exists():
            if stamp.read_text().strip() != digest:
                raise SystemExit(f'Source revision changed: {dest}; use a separate SDK directory')
            continue
        if dest.exists() and any(dest.iterdir()):
            raise SystemExit(f'Untracked dependency tree: {dest}; refusing to overwrite')
        dest.parent.mkdir(parents=True, exist_ok=True)
        with tempfile.TemporaryDirectory(dir=dest.parent) as tmp:
            tmp = Path(tmp)
            if key == 'meson':
                with zipfile.ZipFile(archive) as z:
                    z.extractall(tmp)
            else:
                with tarfile.open(archive) as tar:
                    tar.extractall(tmp, filter='data')
            children = list(tmp.iterdir())
            root = tmp if key == 'meson' else children[0]
            shutil.copytree(root, dest, dirs_exist_ok=True)
        stamp.write_text(digest + '\n')


    prepare_host_tools(here, sdk, run)
    prepare_vulkan_headers(here, sdk, run)
    patches = here.parents[1]/'personality/libc/patches'
    for name, patch_name in [('zlib','zlib-aluminos.patch'), ('png','libpng-1.6.50-apng.patch')]:
        argv = ['patch','--batch','--force','--fuzz=0','-p1','-i',str(patches/patch_name)]
        source = sdk/'native-source'/name
        if subprocess.run(argv+['--reverse','--dry-run'],cwd=source,capture_output=True).returncode:
            subprocess.run(argv+['--forward'],cwd=source,check=True)


def prepare_vulkan_headers(here, sdk, run):
    pin = json.loads((here.parent/'mesa/sources.json').read_text())['mesa']
    work = here.parents[1]/'target/mesa'
    work.mkdir(parents=True, exist_ok=True)
    archive = work/('mesa-'+pin['revision']+'.tar.gz')
    if not archive.exists():
        partial = archive.with_suffix('.download')
        run('curl','-fsSL','--retry','3','--proto','=https','--proto-redir','=https','-o',partial,pin['url'])
        partial.rename(archive)
    include = sdk/f'sysroots/{architecture()}/usr/include'
    include.mkdir(parents=True, exist_ok=True)
    stamp = include/'.mesa-headers-revision'
    if stamp.exists() and stamp.read_text().strip()==pin['revision']:
        return
    with archive.open('rb') as stream:
        if hashlib.file_digest(stream,'sha256').hexdigest()!=pin['sha256']:
            raise ValueError('Mesa headers source mismatch')
    prefix = 'mesa-'+pin['revision']+'/include/'
    with tarfile.open(archive) as tar, tempfile.TemporaryDirectory(dir=work) as temporary:
        members = [m for m in tar if any(m.name.startswith(prefix+name+'/') for name in ('vulkan','vk_video'))]
        tar.extractall(temporary, members=members, filter='data')
        for name in ('vulkan','vk_video'):
            shutil.copytree(Path(temporary)/prefix/name, include/name, dirs_exist_ok=True)
    stamp.write_text(pin['revision']+'\n')


def prepare_host_tools(here, sdk, run):
    destination=sdk/'host/python'
    locks = (here/'current/host-sources.lock').read_text() + '\n' + (here/'artifacts.lock').read_text()
    for line in locks.splitlines():
        fields=line.split()
        if len(fields)!=4 or fields[1]!='wheel':continue
        digest,_,name,url=fields
        if platform.machine() not in name: continue
        archive=sdk/'downloads'/name
        if not archive.exists():
            partial=archive.with_suffix('.partial')
            run('curl','-fL','--retry','3','--proto','=https','-o',partial,url)
            partial.rename(archive)
        with archive.open('rb') as stream:
            if hashlib.file_digest(stream,'sha256').hexdigest()!=digest:
                raise ValueError('Host tool hash mismatch: '+name)
        tool=name.split('-')[0]
        stamp=destination/('.'+tool+'-sha256')
        if not stamp.exists() or stamp.read_text().strip()!=digest:
            with zipfile.ZipFile(archive) as wheel:
                wheel.extractall(destination)
            binary=destination/tool/'data/bin'/tool
            binary.chmod(0o755)
            link=destination/'bin'/tool;link.parent.mkdir(parents=True,exist_ok=True)
            link.unlink(missing_ok=True);link.symlink_to(binary)
            stamp.write_text(digest+'\n')


def build(here, sdk, run):
    prepare(here, sdk, run)
    run('bash', here / 'dependencies.sh', architecture())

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
    entries = {}
    for name in ('browser-artifacts.lock', 'web-cpu-artifacts.lock', 'current/dependencies.lock'):
        for line in (here / name).read_text().splitlines():
            if line and not line.startswith('#'):
                digest, archive, url = line.split()
                key = archive.split('-')[0].split('.')[0]
                key = {'fast_float': 'fastfloat'}.get(key, key)
                entries[key] = (digest, archive, url)
    for line in (here / 'artifacts.lock').read_text().splitlines():
        fields = line.split()
        if len(fields) == 4 and fields[2].startswith('meson-'):
            entries['meson'] = (fields[0], fields[2], fields[3])
    required = ('meson', 'icu', 'simdjson', 'libtommath', 'openssl', 'zlib', 'libxml2',
                'sqlite', 'gn', 'freetype', 'fontconfig', 'expat', 'harfbuzz', 'brotli',
                'woff2', 'jpeg', 'png', 'webp', 'avif', 'dav1d', 'highway', 'jxl',
                'ffmpeg', 'libpsl', 'sdl', 'gperf', 'skcms')
    for key in required:
        if key in ('gn','skcms'):
            prepare_git(here, sdk, key, run)
            continue
        digest, name, url = entries[key]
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
            root = tmp if key in ('gn', 'meson', 'skcms') else children[0]
            shutil.copytree(root, dest, dirs_exist_ok=True)
        stamp.write_text(digest + '\n')


    prepare_host_tools(here, sdk, run)
    prepare_vulkan_headers(here, sdk, run)
    # libjxl ships this pinned subproject as a gitlink rather than archive data.
    skcms = sdk/'native-source/jxl/third_party/skcms'
    if skcms.exists() and not skcms.is_symlink() and not any(skcms.iterdir()):
        skcms.rmdir()
    if not skcms.exists():
        skcms.symlink_to(sdk/'native-source/skcms', target_is_directory=True)
    patches = here.parents[1]/'personality/libc/patches'
    for name, patch_name in [('icu','icu-aluminos.patch'), ('zlib','zlib-aluminos.patch'),
                             ('libtommath','libtommath-aluminos.patch'), ('openssl','openssl-aluminos.patch'),
                             ('sdl','sdl-aluminos.patch'), ('ffmpeg','ffmpeg-aluminos.patch'),
                             ('png','libpng-1.6.50-apng.patch')]:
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


def prepare_git(here, sdk, name, run):
    # Gitiles tar packaging is not byte-stable; pin its Git object instead.
    rows = [line.split() for line in (here/'current/host-sources.lock').read_text().splitlines()]
    revision, _, _, url = next(row for row in rows if len(row)==4 and row[1:3]==['git',name])
    destination = sdk/'native-source'/name
    destination.mkdir(parents=True, exist_ok=True)
    if not (destination/'.git').is_dir():
        if any(destination.iterdir()):
            raise ValueError('Untracked dependency tree: '+str(destination))
        run('git','-C',destination,'init','-q')
    current = subprocess.run(['git','-C',str(destination),'rev-parse','HEAD'],capture_output=True,text=True)
    if current.returncode or current.stdout.strip()!=revision:
        run('git','-C',destination,'fetch','--depth=1',url,revision)
        run('git','-C',destination,'checkout','--detach',revision)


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
    os.environ['ALUMINOS_FFMPEG_VULKAN_HEADERS'] = str(sdk/f'sysroots/{architecture()}/usr/include')
    for stage, arch in [('gperf-host', 'host'), ('gn-host', 'host'), ('icu-host', 'host'), ('icu', architecture()),
                        ('simple-deps', architecture()), ('openssl', architecture()),
                        ('web-deps', architecture()), ('font-deps', architecture()),
                        ('image-deps', architecture()), ('libpsl', architecture()),
                        ('sdl', architecture()), ('ffmpeg', architecture())]:
        run('bash', here / 'dependencies.sh', stage, arch)

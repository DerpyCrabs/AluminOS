"""Reuse native shader tools; provision a pinned optimizer only when needed."""
import hashlib
import os
from pathlib import Path
import shutil
import subprocess
import tarfile
import tempfile

TOOLS = 'ef96ed763b43b59b33b31b362f09a02b729fa1c9'
SOURCES = {
    'tools': ('SPIRV-Tools', TOOLS, '82c62146083fd558735a3171cf97cfc47903ca7d368482e87f94bd44883c0f00'),
    'headers': ('SPIRV-Headers', '496543121ce6419f23d6fa5d7194ba66c36212d2', 'a9bb9c48713245eacf97cc539b6f1d45405a92d8813f8b82e635f0a085ee9898'),
}


def compatible(binary, env):
    return binary is not None and '--canonicalize-ids' in subprocess.check_output(
        [str(binary), '--help'], env=env, text=True)


def environment(root, env):
    if compatible(shutil.which('spirv-opt', path=env.get('PATH')), env):
        return env
    work = Path(root)/'target/host-tools/spirv'
    build = work/TOOLS/'build'
    binary = build/'tools/spirv-opt'
    if not binary.is_file():
        for name, (project, revision, digest) in SOURCES.items():
            source = work/TOOLS/name
            if source.exists():
                if (source/'.source-sha256').read_text().strip() != digest:
                    raise ValueError('shader tool source identity changed')
                continue
            archive = work/'downloads'/(name+'.tar.gz')
            archive.parent.mkdir(parents=True, exist_ok=True)
            if not archive.exists():
                pending = archive.with_suffix('.partial')
                subprocess.run(['curl', '-fL', '--retry', '2', '-o', str(pending),
                                f'https://codeload.github.com/KhronosGroup/{project}/tar.gz/{revision}'], env=env, check=True)
                pending.replace(archive)
            with archive.open('rb') as stream:
                if hashlib.file_digest(stream, 'sha256').hexdigest() != digest:
                    raise ValueError('shader tool archive checksum mismatch')
            source.parent.mkdir(parents=True, exist_ok=True)
            with tempfile.TemporaryDirectory(dir=source.parent) as temporary:
                with tarfile.open(archive) as bundle: bundle.extractall(temporary, filter='data')
                extracted = Path(temporary)/(project+'-'+revision)
                (extracted/'.source-sha256').write_text(digest+'\n')
                extracted.rename(source)
        subprocess.run(['cmake', '-S', str(work/TOOLS/'tools'), '-B', str(build), '-G', 'Ninja',
                        '-DCMAKE_BUILD_TYPE=Release', '-DSPIRV_SKIP_TESTS=ON', '-DSPIRV_WERROR=OFF',
                        '-DSPIRV_TOOLS_USE_MIMALLOC=OFF', '-DSPIRV-Headers_SOURCE_DIR='+str(work/TOOLS/'headers')],
                       env=env, check=True)
        subprocess.run(['cmake', '--build', str(build), '--target', 'spirv-opt', '--parallel', '8'], env=env, check=True)
    if not compatible(binary, env): raise ValueError('native shader optimizer lacks canonicalize-ids')
    return dict(env, PATH=str(binary.parent)+os.pathsep+env.get('PATH', ''))

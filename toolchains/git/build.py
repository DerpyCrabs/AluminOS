# SPDX-License-Identifier: MIT
"""Build upstream Git for the runner's native runtime through remote.sh.
This produces archives only; compilation is not filesystem qualification.
"""
import hashlib
import json
import os
import platform
from pathlib import Path
import shlex
import subprocess
import tarfile
import time
import sys

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT/'toolchains/cxx/current'))
from target import architecture, abi_flags
VERSION = '2.56.0'
SHA256 = '26c56c296b38c0695b26fa95f475f1d01704d2d38e73465ca30b0b2f5dc789d3'


def sha(path):
    with path.open('rb') as stream:
        return hashlib.file_digest(stream, 'sha256').hexdigest()


def extract(archive, work, name):
    source = work/name
    # Re-extract authenticated source without deleting reusable compiler output.
    with tarfile.open(archive) as tar:
        for member in tar:
            path = Path(member.name)
            if path.parts[0] != source.name or '..' in path.parts or path.is_absolute():
                raise ValueError('unsafe Git archive path')
            if member.isdir(): continue
            target = work/path
            if member.issym():
                if not (target.parent/member.linkname).resolve().is_relative_to(source.resolve()):
                    raise ValueError('Git symlink escapes source')
                target.parent.mkdir(parents=True, exist_ok=True)
                if target.is_symlink():
                    if os.readlink(target) != member.linkname: raise ValueError('changed Git symlink')
                elif target.exists(): raise ValueError('Git symlink replaced by file')
                else: target.symlink_to(member.linkname)
                continue
            if not member.isfile(): raise ValueError('unsupported Git archive entry')
            if target.is_symlink() or not target.resolve().is_relative_to(source.resolve()):
                raise ValueError('Git source file escapes source')
            target.parent.mkdir(parents=True, exist_ok=True)
            data = tar.extractfile(member).read()
            if not target.exists() or target.read_bytes() != data:
                target.write_bytes(data)
                target.chmod(member.mode & 0o777)
    return source


def main():
    subprocess.run([sys.executable, '-B', str(Path(__file__).with_name('test_build.py'))], check=True)
    work = ROOT/'target/git-port'
    work.mkdir(parents=True, exist_ok=True)
    invocation = ROOT/'target/xtask/logs'/('run-'+str(time.time_ns())+'-'+str(os.getpid()))
    invocation.mkdir(parents=True)
    print('Invocation: '+str(invocation), flush=True)
    archive = work/('git-'+VERSION+'.tar.xz')
    if not archive.exists():
        temporary = archive.with_suffix('.download')
        subprocess.run(['curl', '--fail', '--location', '--max-time', '120',
            'https://www.kernel.org/pub/software/scm/git/'+archive.name, '-o', str(temporary)], check=True)
        if sha(temporary) != SHA256:
            raise ValueError('Git source checksum mismatch')
        temporary.replace(archive)
    if sha(archive) != SHA256:
        raise ValueError('Git source checksum mismatch')
    source = work/('git-'+VERSION)
    extract(archive, work, source.name)
    sdk = ROOT/'target/ladybird-upgrade/current-sdk'
    llvm = sdk/'host/usr/lib/llvm-19/bin'
    sysroot = sdk/f'sysroots/{architecture()}'
    env = dict(os.environ, LD_LIBRARY_PATH=str(sdk/f'host/usr/lib/{platform.machine()}-linux-gnu'))
    for name in ('CPATH', 'C_INCLUDE_PATH', 'CPLUS_INCLUDE_PATH', 'LIBRARY_PATH'):
        env.pop(name, None)
    resource = subprocess.check_output([str(llvm/'clang'), '-print-resource-dir'], env=env, text=True).strip()
    cc = shlex.join([str(llvm/'clang'), f'--target={architecture()}-unknown-aluminos', '--sysroot='+str(sysroot)])
    cflags = shlex.join(['-O2', '-g', '-ffreestanding', '-fno-stack-protector', '-fno-pic', '-fno-pie',
        '-funwind-tables', '-ftls-model=local-exec', '-D__aluminos__=1', '-D_GNU_SOURCE=1',
        '-nostdinc', '-isystem', str(sysroot/'usr/include'), '-isystem', resource+'/include',
        *abi_flags()])
    makefile = source/'aluminos.mk'
    recipe = ('include Makefile\n.PHONY: aluminos-native\naluminos-native: libAluminOSGit.a\n'
        'libAluminOSGit.a: $(LIB_OBJS) $(BUILTIN_OBJS) git.o common-init.o aluminos.mk\n'
        '\t$(RM) $@\n\t$(AR) rcsD $@ $(filter %.o,$^)\n')
    if not makefile.exists() or makefile.read_text() != recipe:
        makefile.write_text(recipe)
    command = ['make', '-f', str(makefile), '-j8', 'aluminos-native', 'CC='+cc, 'AR='+str(llvm/'llvm-ar'),
        'CFLAGS='+cflags, 'uname_S=AluminOS', 'uname_M='+architecture(), 'NO_CURL=YesPlease',
        'NO_GETTEXT=YesPlease', 'NO_TCLTK=YesPlease', 'NO_OPENSSL=YesPlease',
        'NO_RUST=YesPlease', 'CSPRNG_METHOD=getentropy', 'NO_ICONV=YesPlease', 'NO_PTHREADS=YesPlease',
        'NO_REGEX=YesPlease', 'NO_UNIX_SOCKETS=YesPlease', 'NO_PERL=YesPlease', 'NO_PYTHON=YesPlease']
    receipt = dict(version=1, git=VERSION, archive_sha256=SHA256, argv=command, cwd=str(source),
        compiler_sha256=sha(llvm/'clang'), archiver_sha256=sha(llvm/'llvm-ar'),
        scope='cross-compiled Git archive only; no native execution or ext4 acceptance')
    (invocation/'command.json').write_text(json.dumps(receipt, indent=2)+'\n')
    with (invocation/'build.log').open('w') as log:
        result = subprocess.run(command, cwd=source, env=env, stdout=log, stderr=subprocess.STDOUT)
    receipt['exit_code'] = result.returncode
    if result.returncode == 0:
        receipt['output'] = dict(path=str(source/'libAluminOSGit.a'), sha256=sha(source/'libAluminOSGit.a'))
    (invocation/'result.json').write_text(json.dumps(receipt, indent=2)+'\n')
    print(json.dumps(dict(exit_code=result.returncode, log=str(invocation/'build.log'))), flush=True)
    raise SystemExit(result.returncode)


if __name__ == '__main__': main()

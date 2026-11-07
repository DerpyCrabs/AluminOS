"""Authenticated native frontend compile inputs; host and guest ISA are distinct."""
import hashlib
from pathlib import Path

COMPILER_SHA256='4060e277c6c20c389669d58a15505ba6e663c358020a0a32700a63b9169173c1'
TARGETS={'aarch64':'aarch64-unknown-aluminos','x86_64':'x86_64-unknown-aluminos'}

def sha(path):
    return hashlib.sha256(Path(path).read_bytes()).hexdigest()

def target(flags,expected=None):
    selected=[flag.removeprefix('--target=') for flag in flags if flag.startswith('--target=')]
    if len(selected)!=1 or selected[0] not in TARGETS.values():
        raise ValueError('one supported AluminOS compiler target required')
    arch=next(arch for arch,triple in TARGETS.items() if triple==selected[0])
    if expected is not None and expected!=arch:raise ValueError('compile database target differs from requested guest')
    if arch=='x86_64' and not all(flag in flags for flag in ('-mno-red-zone','-mcmodel=kernel','-march=x86-64')):
        raise ValueError('pinned x86 kernel ABI flags required')
    return arch

def authenticate(flags):
    compiler=Path(flags[0])
    if not compiler.is_absolute() or sha(compiler)!=COMPILER_SHA256:
        raise ValueError('compiler differs from pinned frontend compiler')
    # Both accepted databases are produced by the ARM-hosted cross compiler.
    # This host library path never follows the guest target/sysroot architecture.
    libraries=compiler.parents[2]/'aarch64-linux-gnu'
    if not libraries.is_dir():raise ValueError('pinned compiler host libraries missing')
    return compiler,libraries

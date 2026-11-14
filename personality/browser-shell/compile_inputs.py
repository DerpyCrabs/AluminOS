"""Current SDK compile inputs; host and guest ISA are distinct."""
from pathlib import Path

TARGETS={'aarch64':'aarch64-unknown-aluminos','x86_64':'x86_64-unknown-aluminos'}
COMPILER='host/usr/lib/llvm-19/bin/clang++'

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
    if not compiler.is_absolute() or compiler.parts[-6:]!=Path(COMPILER).parts:
        raise ValueError('current SDK compiler required')
    sdk=compiler.parents[5]
    if not compiler.is_file():raise ValueError('current SDK compiler missing')
    import platform
    libraries=sdk/'host/usr/lib'/f'{platform.machine()}-linux-gnu'
    return compiler,libraries if libraries.is_dir() else None

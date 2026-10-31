"""Explicit native-app target admission and pristine frozen replay firmware."""
import hashlib
import json
from pathlib import Path

_PLATFORMS = {
    'aarch64': ('qemu-virt', 'BOOTAA64.EFI', 'kvm',
                'toolchains/firmware/arm/evidence/artifacts/AAVMF_VARS.no-net.fd',
                'b3b855c5a80310168051164986855692d1bdb06e67619856177965cd87c6774f'),
    'x86_64': ('qemu-q35', 'BOOTX64.EFI', 'tcg',
               'toolchains/firmware/evidence/artifacts/OVMF_VARS_4M.no-net.fd',
               '5d2ac383371b408398accee7ec27c8c09ea5b74a0de0ceea6513388b15be5d1e'),
}

def _platform(target):
    try: return _PLATFORMS[target]
    except KeyError: raise ValueError('native apps require explicit aarch64 or x86_64 target') from None

def board(target): return _platform(target)[0]
def efi(target): return _platform(target)[1]
def template(target): return Path(_platform(target)[3])
def vars_sha256(target): return _platform(target)[4]

def validate_replay(target, args):
    expected = _platform(target)
    if not args or Path(args[0]).name != 'qemu-system-'+target:
        raise ValueError('recorded emulator differs from native app target')
    if args.count('-accel') != 1 or args.index('-accel')+1 >= len(args) or args[args.index('-accel')+1] != expected[2]:
        raise ValueError('recorded accelerator differs from admitted native app profile')

def fresh_vars(boot, destination, target, *, expected_sha256=None):
    source = Path(boot).parent/'source'/template(target)
    if source.is_symlink() or not source.is_file():
        raise ValueError('recorded invocation needs its frozen pristine target VARS template')
    data = source.read_bytes(); digest = hashlib.sha256(data).hexdigest()
    if digest != (expected_sha256 or vars_sha256(target)):
        raise ValueError('pristine target VARS template differs from launch pin')
    destination = Path(destination)
    with destination.open('xb') as output: output.write(data)
    destination.chmod(0o600)
    destination.with_suffix('.input.json').write_text(json.dumps({
        'source': str(source), 'sha256': digest, 'target': target,
        'policy': 'fresh pinned template; output writable by firmware',
    }, indent=2)+'\n')
    return destination

def initial_document_ready(target, serial, requests):
    """The preserved x86 entry has no ARM diagnostic readyState export.

    Callers also require independent current shell-overlay and primary-content
    pixels before physical input; application rows have their own stronger wait.
    """
    _platform(target)
    if target == 'aarch64':return '"readyState":"complete"' in serial
    import re
    return re.search(r'DERP GET /desktop status=200(?=\s|$)',requests) is not None

# These physical workflows have fixed finite app/title regions at either
# admitted desktop extent. A requested QEMU mode alone never qualifies them.
DISPLAY_EXTENTS=((1024,768),(1280,800),(1920,1080))
def display_ready(width,height,serial):
    import re
    if (width,height) not in DISPLAY_EXTENTS:return False
    viewports=re.findall(r'Shell viewport view=2 width=(\d+) height=(\d+)(?=\s|$)',serial)
    modes=re.findall(r'output-mode width=(\d+) height=(\d+)(?=\s|$)',serial)
    if not viewports or tuple(map(int,viewports[-1]))!=(width,height):return False
    if modes and tuple(map(int,modes[-1]))!=(width,height):return False
    return (width,height)==(1024,768) or bool(modes)

def pointer(x,y,width,height):
    if (width,height) not in DISPLAY_EXTENTS or not (0<=x<width and 0<=y<height):raise ValueError('input outside admitted scanout')
    return round(x*32767/(width-1)),round(y*32767/(height-1))

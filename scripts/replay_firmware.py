"""Fresh writable target firmware variables for recorded-image test replays."""
import hashlib
import json
from pathlib import Path

ARM_VARS_SHA256 = 'b3b855c5a80310168051164986855692d1bdb06e67619856177965cd87c6774f'
TEMPLATE = Path('toolchains/firmware/arm/evidence/artifacts/AAVMF_VARS.no-net.fd')
X86_VARS_SHA256 = '5d2ac383371b408398accee7ec27c8c09ea5b74a0de0ceea6513388b15be5d1e'
X86_TEMPLATE = Path('toolchains/firmware/evidence/artifacts/OVMF_VARS_4M.no-net.fd')

def fresh_arm_vars(boot, destination, expected_sha256=ARM_VARS_SHA256):
    return _fresh_vars(boot,destination,TEMPLATE,expected_sha256,'ARM')

def fresh_x86_vars(boot, destination, expected_sha256=X86_VARS_SHA256):
    return _fresh_vars(boot,destination,X86_TEMPLATE,expected_sha256,'x86')

def _fresh_vars(boot, destination, template, expected_sha256, target):
    source = Path(boot).parent / 'source' / template
    if source.is_symlink() or not source.is_file():
        raise ValueError(f'recorded invocation needs its frozen pristine {target} VARS template')
    data = source.read_bytes()
    if hashlib.sha256(data).hexdigest() != expected_sha256:
        raise ValueError(f'pristine {target} VARS template differs from the launch pin')
    destination = Path(destination)
    with destination.open('xb') as output:
        output.write(data)
    destination.chmod(0o600)
    destination.with_suffix('.input.json').write_text(json.dumps({
        'source': str(source), 'sha256': hashlib.sha256(data).hexdigest(),
        'policy': 'fresh pinned template; output writable by firmware',
    }, indent=2) + '\n')
    return destination

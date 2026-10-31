"""Fresh writable ARM firmware variables for recorded-image test replays."""
import hashlib
import json
from pathlib import Path

ARM_VARS_SHA256 = 'b3b855c5a80310168051164986855692d1bdb06e67619856177965cd87c6774f'
TEMPLATE = Path('toolchains/firmware/arm/evidence/artifacts/AAVMF_VARS.no-net.fd')

def fresh_arm_vars(boot, destination, expected_sha256=ARM_VARS_SHA256):
    source = Path(boot).parent / 'source' / TEMPLATE
    if source.is_symlink() or not source.is_file():
        raise ValueError('recorded invocation needs its frozen pristine ARM VARS template')
    data = source.read_bytes()
    if hashlib.sha256(data).hexdigest() != expected_sha256:
        raise ValueError('pristine ARM VARS template differs from the launch pin')
    destination = Path(destination)
    with destination.open('xb') as output:
        output.write(data)
    destination.chmod(0o600)
    destination.with_suffix('.input.json').write_text(json.dumps({
        'source': str(source), 'sha256': hashlib.sha256(data).hexdigest(),
        'policy': 'fresh pinned template; output writable by firmware',
    }, indent=2) + '\n')
    return destination

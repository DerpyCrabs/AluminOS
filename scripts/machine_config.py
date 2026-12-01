"""Hardware inventory shared by the remote dispatcher and system publisher.

Architecture selects the compiler ABI; graphics selects the device backend.
Neither selects an application or a diagnostic kernel.
"""
import json
from pathlib import Path
import sys

NVIDIA_GPU = '0000:04:00.0'
NVIDIA_AUDIO = '0000:04:00.1'
INVENTORY = Path(__file__).with_name('machines.json')


def configuration(name):
    machines = json.loads(INVENTORY.read_text())
    if name not in machines:
        raise ValueError(f'Unknown machine {name!r}; choose one of {", ".join(machines)}')
    result = dict(machines[name], name=name)
    if result['arch'] not in ('aarch64', 'x86_64') or result['graphics'] not in ('virtio', 'nvidia'):
        raise ValueError('Unsupported CPU ABI or graphics backend')
    return result


if __name__ == '__main__':
    try:
        value = configuration(sys.argv[1])
        print(value[sys.argv[2]] if len(sys.argv) == 3 else json.dumps(value))
    except (ValueError, KeyError, IndexError) as error:
        raise SystemExit(str(error))

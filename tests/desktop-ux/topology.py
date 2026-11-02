"""Match requested vCPUs to QEMU threads and completed guest scheduler admission."""
import re


def validate(serial, qemu_cpus, expected):
    if type(expected) is not int or not 1 <= expected <= 64:
        raise ValueError('invalid requested CPU count')
    if sorted(cpu['cpu-index'] for cpu in qemu_cpus) != list(range(expected)):
        raise ValueError('QEMU virtual CPU topology mismatch')
    records = re.findall(r'^AluminOS: SMP ONLINE cpus=(\d+) mask=(0x[0-9a-f]+)\s*$', serial, re.M)
    if len(records) != 1:
        raise ValueError('one completed guest SMP admission required')
    count, mask = records[0]
    if int(count) != expected or int(mask, 16) != (1 << expected) - 1:
        raise ValueError('guest scheduler topology mismatch')
    return {'cpus': expected, 'online_mask': mask, 'qemu_cpus': qemu_cpus}

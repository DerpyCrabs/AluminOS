"""Closed launch contracts for native shell functional replays."""
from pathlib import Path


def validate(args, target):
    def option(name):
        if args.count(name) != 1:
            raise ValueError(f'one {name} required')
        return args[args.index(name)+1]
    if target not in ('aarch64', 'x86_64') or target not in Path(args[0]).name:
        raise ValueError('shell replay target differs from frozen QEMU')
    if option('-m') != '8192M' or option('-smp') != '1':
        raise ValueError('shell replay requires the admitted 8GiB single CPU profile')
    if option('-accel') != ('kvm' if target == 'aarch64' else 'tcg'):
        raise ValueError('shell replay accelerator differs from runner contract')
    if target == 'x86_64' and option('-machine') != 'pc-q35-8.2,acpi=on':
        raise ValueError('x86 shell replay requires Q35')
    devices = [args[i+1].split(',')[0] for i, value in enumerate(args[:-1]) if value == '-device']
    for name in ('virtio-gpu-pci', 'virtio-keyboard-pci', 'virtio-tablet-pci'):
        if devices.count(name) != 1:
            raise ValueError(f'one {name} required')


def firmware(boot, destination, target):
    import replay_firmware
    return getattr(replay_firmware,'fresh_arm_vars' if target=='aarch64' else 'fresh_x86_vars')(boot,destination)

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


def primary_layout(frame, bounds):
    """Primary PageClient has no viewport log: qualify responsive CSS edges."""
    width, height, pixels = frame
    x, y, w, h = bounds
    if len(pixels) != width*height*3 or w < 40 or h < 72:
        return False
    for px, py, rgb in ((x+w-40, y+24, (180,0,0)),
                        (x+w-40, y+48, (180,0,0)),
                        (x+w-40, y+h-24, (255,0,0))):
        if not 0 <= px < width or not 0 <= py < height:
            return False
        offset = (py*width+px)*3
        if tuple(pixels[offset:offset+3]) != rgb:
            return False
    return True


def key_completed(serial, view, code, down):
    """Match this physical key's actual adopted token and successful completion."""
    import re
    punctuation = {'semicolon':59, 'slash':47, 'dot':46, 'minus':45}
    special = {'ctrl':17, 'shift':16, 'ret':13}
    if len(code)==1 and code.isascii() and code.isalnum():
        key,label=ord(code.upper()),ord(code)
    elif code in punctuation:
        key,label=0,punctuation[code]
    elif code in special:
        key,label=special[code],0
    else:
        raise ValueError('unsupported paced physical key')
    adopted=re.findall(rf'Shell input adopted view={view} token=(\d+) key={key} label={label} down={int(down)}(?=\r?\n|$)',serial)
    if len(adopted)>1:raise ValueError('duplicate physical key adoption')
    if not adopted:return None
    token=int(adopted[0])
    completed=re.findall(rf'Shell input completed view={view} token={token} status=(\d+)(?=\r?\n|$)',serial)
    if len(completed)>1 or (completed and completed!=['0']):raise ValueError('rejected or duplicate key completion')
    return token if completed else None

"""Native target ABI, independent of the build host and graphics backend."""
import os
import platform


def architecture():
    value = os.environ.get('ALUMINOS_ARCH', platform.machine())
    if value not in ('x86_64', 'aarch64'):
        raise ValueError(f'Unsupported target architecture: {value}')
    return value


def abi_flags():
    if architecture() == 'x86_64':
        return ['-mno-red-zone', '-mcmodel=kernel', '-march=x86-64']
    return ['-march=armv8-a', '-mstrict-align', '-mabi=aapcs', '-mtp=el1',
            '-mno-outline-atomics', '-mcmodel=small']


def rust_flags():
    flags = '--cfg getrandom_backend="custom" -Ztls-model=local-exec -Crelocation-model=static -Cforce-unwind-tables=yes'
    if architecture() == 'aarch64':
        flags += ' -Ctarget-feature=+tpidr-el1'
    return flags

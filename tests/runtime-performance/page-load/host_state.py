#!/usr/bin/env python3
"""Read-only Spark3 QEMU backing snapshot, outside the timed navigation window."""
import json, pathlib, platform, time

def capture(pid, destination, expected_starttime=None):
    if platform.node() != 'spark-acb5':
        raise RuntimeError('QEMU backing observations run only on spark-3')
    proc = pathlib.Path('/proc') / str(int(pid))
    def identity():
        # comm may contain spaces or parentheses; fields after its last ')'
        # start at field3, so field22 (starttime) is index19.
        return proc.joinpath('stat').read_text().rsplit(')', 1)[1].split()[19]
    began = time.monotonic_ns()
    start = identity()
    if expected_starttime is not None and start != str(expected_starttime):
        raise RuntimeError('QEMU process identity changed before backing observation')
    executable = str(proc.joinpath('exe').resolve(strict=True))
    if 'qemu-system-' not in pathlib.Path(executable).name:
        raise RuntimeError('Backing observation requires an identified QEMU process')
    values = dict(pid=int(pid), starttime=start, executable=executable,
                  command=proc.joinpath('cmdline').read_bytes().decode().rstrip('\0').split('\0'),
                  host=platform.node(), begin_monotonic_ns=began)
    for name in ('smaps_rollup', 'smaps', 'status', 'stat'):
        values[name] = proc.joinpath(name).read_text()
    values['thp'] = {name: pathlib.Path('/sys/kernel/mm/transparent_hugepage', name).read_text().strip()
                     for name in ('enabled', 'defrag')}
    values['host_meminfo'] = pathlib.Path('/proc/meminfo').read_text()
    values['finish_monotonic_ns'] = time.monotonic_ns()
    if identity() != start:
        raise RuntimeError('QEMU process identity changed during backing observation')
    # A snapshot is evidence, not an assertion that guest RAM is equally warm.
    pathlib.Path(destination).write_text(json.dumps(values, indent=2) + '\n')
    return values

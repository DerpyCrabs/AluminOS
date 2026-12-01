"""Strict native wait samples and predeclared legacy/deadline/legacy timing gate."""
import argparse
import hashlib
import json
import re
import shlex
from pathlib import Path

CLASSES = (0, 50_000, 200_000, 1_000_000, 5_000_000, 10_000_000, 16_000_000)


def probe(serial, policy, *, runtime=False):
    if policy not in ('legacy', 'deadline'):
        raise ValueError('explicit policy required')
    if runtime:
        lines=serial.splitlines()
        begin='AluminOS: PRIMARY-IDLE probe=begin'
        end='AluminOS: PRIMARY-IDLE completed before-ap-release=true'
        if lines.count(begin)!=1 or lines.count(end)!=1 or lines.index(end)<=lines.index(begin):
            raise ValueError('incomplete runtime diagnostic')
        smp=[i for i,line in enumerate(lines) if line.startswith('AluminOS: SMP BEGIN cpus=')]
        if len(smp)!=1 or smp[0]<=lines.index(end):
            raise ValueError('AP startup must follow primary wait measurements')
        serial='\n'.join(lines[lines.index(begin):lines.index(end)+1])+'\n'
        if serial.count('AluminOS: PRIMARY-IDLE event-only polls=8 wake=1 wfi=0\n')!=1:
            raise ValueError('missing event-only ownership evidence')
    if not serial.endswith('\n') or 'FAIL' in serial or (not runtime and serial.count('AluminOS: TEST PASS') != 1):
        raise ValueError('incomplete/failed native probe')
    samples, rows = {}, {}
    for line in serial.splitlines():
        if 'PRIMARY-IDLE samples-ns=' in line:
            match = re.fullmatch(r'AluminOS: PRIMARY-IDLE samples-ns=(\d+) values=(\d+(?:,\d+)*)', line)
            if not match:
                raise ValueError('invalid raw samples')
            delay = int(match[1])
            if delay in samples:
                raise ValueError('duplicate raw class')
            values = list(map(int, match[2].split(',')))
            if len(values) != 1000 or any(value > 2**64-1 for value in values):
                raise ValueError('invalid sample count/value')
            samples[delay] = values
        elif 'PRIMARY-IDLE class-ns=' in line:
            match = re.fullmatch(r'AluminOS: PRIMARY-IDLE class-ns=(\d+) count=(\d+) p99-ns=(\d+) max-ns=(\d+) wfi=(\d+)', line)
            if not match:
                raise ValueError('invalid class summary')
            delay, count, p99, maximum, wfi = map(int, match.groups())
            if delay in rows or count != 1000 or not 0 <= wfi <= count:
                raise ValueError('duplicate/invalid class summary')
            if policy == 'legacy' and wfi != 0 or policy == 'deadline' and delay and wfi == 0:
                raise ValueError('selected policy not exercised')
            rows[delay] = dict(count=count, p99_ns=p99, max_ns=maximum, wfi=wfi)
    if tuple(samples) != CLASSES or tuple(rows) != CLASSES:
        raise ValueError('missing/reordered/extra classes')
    for delay, row in rows.items():
        ordered = sorted(samples[delay])
        if row['p99_ns'] != ordered[989] or row['max_ns'] != ordered[-1]:
            raise ValueError('summary differs from actual raw samples')
    return dict(policy=policy, classes=rows, serial_sha256=hashlib.sha256(serial.encode()).hexdigest())


def compare(legacy1, deadline, legacy2):
    if [row['policy'] for row in (legacy1, deadline, legacy2)] != ['legacy', 'deadline', 'legacy']:
        raise ValueError('ordered legacy/deadline/legacy controls required')
    rows = []
    for delay in CLASSES:
        a, b, c = [run['classes'][delay] for run in (legacy1, deadline, legacy2)]
        bound = max(1_000_000, max(a['p99_ns'], c['p99_ns']) + 500_000)
        rows.append(dict(delay_ns=delay, legacy1=a, deadline=b, legacy2=c,
                         p99_bound_ns=bound, passed=b['p99_ns'] <= bound and b['max_ns'] <= 20_000_000))
    return dict(timing_acceptance=all(row['passed'] for row in rows), classes=rows,
                semantics='real native wait outcomes; WFI is not host descheduling or DMA completion')


def replay(directory, policy):
    directory = Path(directory).resolve()
    result = probe((directory/'serial.log').read_text(), policy)
    status = (directory/'result.txt').read_text()
    if 'exit=Some(0)\ntimeout=false\n' not in status or 'result=Ok(Pass)' not in status:
        raise ValueError('probe lifecycle did not complete')
    commands = [row['host-command']['execute'] for row in
                map(json.loads, (directory/'qmp.jsonl').read_text().splitlines()) if 'host-command' in row]
    if commands != ['qmp_capabilities', 'cont']:
        raise ValueError('monitor activity could rescue/perturb a pending wake')
    words = shlex.split((directory/'command.txt').read_text())
    if words[:1] != ['cd'] or words[2] != '&&':
        raise ValueError('unrecognized owned launch')
    args = words[3:]
    for flag, value in [('-accel', 'kvm'), ('-cpu', 'host'), ('-m', '512M'), ('-smp', '4')]:
        if args[args.index(flag)+1] != value:
            raise ValueError('unmatched native probe hardware')
    frozen = directory.parent/'source'
    manifest = json.loads((directory.parent/'source-manifest.json').read_text())['files']
    hashes = {}
    for name in ['kernel/src/primary_idle.rs', 'kernel/src/primary_idle_probe.rs',
                 'kernel/scheduler/src/lib.rs', 'kernel/src/acpi_host.rs', 'arch/aarch64/runtime.rs',
                 'arch/aarch64/interrupt.rs', 'arch/aarch64/time.rs', 'kernel/Cargo.toml',
                 'xtask/src/main.rs', 'xtask/src/desktop_media.rs']:
        path = frozen/name
        if path.is_symlink() or not path.is_file():
            raise ValueError('missing/nonregular frozen source')
        digest = hashlib.sha256(path.read_bytes()).hexdigest()
        if digest != manifest[name]:
            raise ValueError('changed frozen source')
        hashes[name] = digest
    result.update(frozen_source_sha256=hashes, directory=str(directory))
    return result


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest='command', required=True)
    check = sub.add_parser('check')
    check.add_argument('directory', type=Path)
    check.add_argument('--policy', choices=['legacy', 'deadline'], required=True)
    paired = sub.add_parser('compare')
    for name in ['legacy1', 'deadline', 'legacy2']:
        paired.add_argument(name, type=Path)
    args = parser.parse_args()
    if args.command == 'check':
        result = replay(args.directory, args.policy)
    else:
        runs = [replay(path, policy) for path, policy in
                ((args.legacy1, 'legacy'), (args.deadline, 'deadline'), (args.legacy2, 'legacy'))]
        if any(run['frozen_source_sha256'] != runs[0]['frozen_source_sha256'] for run in runs[1:]):
            raise ValueError('policy controls differ in native sources')
        result = compare(*runs)
    print(json.dumps(result, indent=2))

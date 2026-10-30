#!/usr/bin/env python3
"""Bounded real-QEMU tests of the separate deadline SMP opt-in policy.

An accepted paused launch must negotiate QMP; process survival is insufficient.
This does not certify guest timer/IPI delivery (the kernel stage1 gate does).
"""
import argparse
import hashlib
import json
from pathlib import Path
import socket
import subprocess
import tempfile
import time

CPU = 'Nehalem-v1,tcg-tsc-deadline=on,tsc-deadline=on,tsc-frequency=1000000000,enforce'


def launch(binary, cpus, accel, extra_cpu='', extra_args=(), accepted=False):
    with tempfile.TemporaryDirectory(prefix='aluminos-qemu-smp-') as directory:
        qmp = Path(directory) / 'qmp.sock'
        argv = [str(binary), '-machine', 'pc-q35-8.2', '-accel', accel,
                '-smp', cpus, '-cpu', CPU + extra_cpu, '-m', '64M',
                '-display', 'none', '-serial', 'none', '-monitor', 'none',
                '-nodefaults', '-S', '-qmp', f'unix:{qmp},server=on,wait=off', *extra_args]
        child = subprocess.Popen(argv, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        negotiated = False
        failure = None
        try:
            if accepted:
                deadline = time.monotonic() + 5
                while child.poll() is None and time.monotonic() < deadline:
                    try:
                        with socket.socket(socket.AF_UNIX) as channel:
                            channel.settimeout(2)
                            channel.connect(str(qmp))
                            stream = channel.makefile('rwb')
                            greeting = json.loads(stream.readline())
                            assert 'QMP' in greeting, greeting
                            stream.write(b'{"execute":"qmp_capabilities"}\n')
                            stream.flush()
                            reply = json.loads(stream.readline())
                            assert 'return' in reply, reply
                            negotiated = True
                            break
                    except (FileNotFoundError, ConnectionRefusedError):
                        time.sleep(0.01)
                assert negotiated, 'accepted launch did not negotiate QMP'
            else:
                child.communicate(timeout=5)
                assert child.returncode not in (None, 0), 'forbidden launch accepted'
        except Exception as error:
            failure = repr(error)
        finally:
            if child.poll() is None:
                child.terminate()
            stdout, stderr = child.communicate(timeout=5)
        return dict(argv=argv, expected_accept=accepted, qmp_negotiated=negotiated,
                    exit=child.returncode, stdout=stdout.decode(), stderr=stderr.decode(), failure=failure)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--candidate', type=Path, required=True)
    parser.add_argument('--baseline', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    records = []
    opt = ',tcg-tsc-deadline-smp=on'
    cases = [
        (args.baseline, '4', 'tcg,thread=single', '', (), False),
        (args.candidate, '4', 'tcg,thread=single', opt, (), True),
        (args.candidate, '1', 'tcg,thread=single', '', (), True),
        (args.candidate, '4', 'tcg,thread=single', '', (), False),
        (args.candidate, '1', 'tcg,thread=single', opt, (), False),
        (args.candidate, '2', 'tcg,thread=single', opt, (), False),
        (args.candidate, '8', 'tcg,thread=single', opt, (), False),
        (args.candidate, '4,maxcpus=8', 'tcg,thread=single', opt, (), False),
        (args.candidate, '4', 'tcg,thread=multi', opt, (), False),
        (args.candidate, '4', 'tcg,thread=single', opt, ('-icount', 'shift=0'), False),
        (args.candidate, '4', 'tcg,thread=single', opt + ',tcg-tsc-deadline=off', (), False),
    ]
    args.output.mkdir(parents=True, exist_ok=False)
    try:
        for case in cases:
            records.append(launch(*case[:-1], accepted=case[-1]))
    finally:
        (args.output / 'launch-policy.json').write_text(json.dumps(dict(
            binary_sha256={str(path): hashlib.sha256(path.read_bytes()).hexdigest()
                           for path in (args.candidate, args.baseline)},
            completed=len(records), expected=len(cases), cases=records), indent=2) + '\n')
    assert all(record['failure'] is None for record in records), 'launch-policy failure; inspect retained JSON'
    print(f'PASS: {len(records)} deadline SMP launch-policy cases (not guest acceptance)')


if __name__ == '__main__':
    main()

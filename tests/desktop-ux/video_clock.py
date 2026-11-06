"""Verify playback survives the former 450-second wall-clock expiry."""
import json
import re
import time
from pathlib import Path


def verify(serial):
    if 'TEST FAIL' in serial or 'browser-fatal' in serial:
        raise ValueError('browser failed during clock observation')
    samples=[]
    for line in serial.splitlines():
        if not line.startswith('AluminOS-kvm-wall-clock '):continue
        fields=dict(word.split('=',1) for word in line.split()[1:])
        if fields.pop('source')!='kvm-clock-pairing' or fields.pop('status')!='0':
            raise ValueError('fresh KVM clock required')
        samples.append({key:int(value) for key,value in fields.items()})
    if not samples or not samples[0]['reason']&1:return None
    origin=samples[0]['origin-ns']
    if any(s['origin-ns']!=origin or s['received-ns']<s['paired-ns'] for s in samples):
        raise ValueError('clock sample identity/order changed')
    for previous,current in zip(samples,samples[1:]):
        counter=current['paired-ns']-previous['paired-ns']
        wall=current['unix-ns']-previous['unix-ns']
        if counter<0 or abs(wall-counter)>2_000_000_000:
            raise ValueError('fresh wall time stopped or diverged during playback')
    if any(s['reason']&2 and s['paired-ns']-origin<450_000_000_000 for s in samples):
        raise ValueError('premature clock boundary evidence')
    elapsed=samples[-1]['paired-ns']-origin
    if elapsed<480_000_000_000 or not any(s['reason']&2 for s in samples):return None
    frames=[int(v) for v in re.findall(r'gpu-painting backend=ganesh-vulkan frame=(\d+)',serial)]
    if len(frames)<2 or frames[-1]-frames[0]<12_000:return None
    # Require a new GPU publication after the successful post-boundary clock read.
    tail=serial.rsplit('AluminOS-kvm-wall-clock ',1)[1]
    if 'gpu-painting backend=ganesh-vulkan' not in tail:return None
    return dict(verified=True,elapsed_ns=elapsed,painted_frames=frames[-1]-frames[0],
                clock_samples=samples,scope='Fresh guest wall-clock reads and continuing GPU browser publication beyond 480 seconds; not an acoustic latency measurement or a unique-video-frame count.')


def observe(directory):
    directory=Path(directory);deadline=time.monotonic()+560
    ready=directory/'observation-ready.json'
    while not ready.exists():
        if (directory/'outcome.json').exists() or time.monotonic()>deadline:raise RuntimeError('observation did not start')
        time.sleep(1)
    pid=json.loads(ready.read_text())['qemu_pid']
    proc=Path(f'/proc/{pid}/stat')
    identity=proc.read_text().rsplit(')',1)[1].split()[19]
    while True:
        if not proc.exists() or proc.read_text().rsplit(')',1)[1].split()[19]!=identity:raise RuntimeError('observed VM terminated')
        result=verify((directory/'serial.log').read_text())
        if result:
            (directory/'video-clock.json').write_text(json.dumps(result,indent=2))
            (directory/'observation-release').touch()
            print('Playback continued beyond 480 seconds with fresh KVM time',flush=True)
            return
        if time.monotonic()>deadline:raise RuntimeError('clock/playback boundary not verified')
        time.sleep(1)


if __name__=='__main__':
    import sys
    observe(sys.argv[1])

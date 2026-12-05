"""Disposable NVMe images for the ordinary system runner; never host devices."""
import atexit
import hashlib
import json
import os
import re
from pathlib import Path

SIZE = 8 * 1024 * 1024
FORMATS = ((1, 512), (9, 4096))
_BACKENDS = {}

def close(directory):
    backend = _BACKENDS.pop(str(Path(directory)), None)
    if backend is not None:
        backend.close()

@atexit.register
def _close_backends():
    for directory in list(_BACKENDS):
        close(directory)


def enabled():
    value = os.environ.get('ALUMINOS_NVME', '0')
    if value not in ('0', '1', 'write', 'fault', 'write-fault', 'flush-fault', 'cancel', 'timeout'):
        raise ValueError('ALUMINOS_NVME must be 0, 1, write, fault, write-fault, flush-fault, cancel or timeout')
    return value != '0'

def probe_ready(serial):
    if not enabled():
        return True
    count=serial.splitlines().count('AluminOS: browser-native NVMe probe result=PASS namespaces=2')
    if count>1:
        raise ValueError('NVMe startup probe reported success repeatedly')
    return count==1

def writes():
    enabled()
    return os.environ.get('ALUMINOS_NVME', '0') in ('write', 'fault', 'write-fault', 'flush-fault', 'cancel', 'timeout')

def faults():
    enabled()
    return os.environ.get('ALUMINOS_NVME', '0') in ('fault', 'write-fault', 'flush-fault', 'cancel', 'timeout')

def fault_operation():
    return {'write-fault':'Write','flush-fault':'Flush','cancel':'Cancel','timeout':'Timeout'}.get(os.environ.get('ALUMINOS_NVME'),'Read')

MODULE='    module_path: boot():/nvme-write-request\n    module_string: aluminos-nvme-write-v1\n'
REQUESTS={'write':b'disposable-nvme-write-v1\n','fault':b'disposable-nvme-fault-v1\n',
          'write-fault':b'disposable-nvme-write-fault-v1\n','flush-fault':b'disposable-nvme-flush-fault-v1\n',
          'cancel':b'disposable-nvme-cancel-v1\n','timeout':b'disposable-nvme-timeout-v1\n'}

def request_payload():
    enabled()
    return REQUESTS.get(os.environ.get('ALUMINOS_NVME','0'))

def stage_request(esp):
    request=request_payload()
    if request is None:
        return
    config = esp/'limine.conf'
    text = config.read_text()
    path = esp/'nvme-write-request'
    if path.exists() or 'aluminos-nvme-write-v1' in text:
        raise ValueError('NVMe write request already staged')
    path.write_bytes(request)
    config.write_text(text+MODULE)

def pattern(nsid, sector):
    return bytes((nsid * 17 + sector * 13 + i) % 251 for i in range(512))

def final_sector(nsid, sector):
    if faults() and fault_operation() in ('Flush','Timeout') and nsid==1 and sector==1024:
        return bytes([0xa7])*512
    if 641 <= sector < 650:
        return bytes((nsid*19 + ((sector-641)*512+i)*7)%251 for i in range(512))
    if 128 <= sector < 160:
        slot, within = divmod(sector-128, 16)
        return bytes((nsid*17 + 31*29 + slot*7 + within*512 + i) % 251 for i in range(512))
    for offset in range(8):
        start=256+offset*33
        if start <= sector < start+9:
            return bytes((nsid*17 + offset*31 + 9*7 + (sector-start)*512+i)%251 for i in range(512))
    return pattern(nsid, sector)

def fnv64(data):
    value = 0xcbf29ce484222325
    for byte in data:
        value = ((value ^ byte) * 0x100000001b3) & ((1 << 64) - 1)
    return f'{value:016x}'

def arguments(directory):
    if not enabled():
        return []
    directory = Path(directory)
    args = ['-device', 'nvme,id=nvme0,serial=ALUMINOS-NVME-TEST,use-intel-id=off']
    records = []
    for nsid, block in FORMATS:
        path = directory / f'nvme-{nsid}.raw'
        digest = hashlib.sha256()
        with path.open('xb') as stream:
            for sector in range(SIZE // 512):
                data = pattern(nsid, sector)
                stream.write(data)
                digest.update(data)
        records.append(dict(nsid=nsid, block=block, size=SIZE, sha256=digest.hexdigest()))
        backend = str(path)
        if faults() and nsid == 1 and fault_operation() not in ('Cancel','Timeout'):
            config=directory/'nvme-blkdebug.conf'
            event={'Read':'read_aio','Write':'write_aio','Flush':'flush_to_disk'}[fault_operation()]
            sector='' if fault_operation()=='Flush' else 'sector = "1024"\n'
            config.write_text(f'[inject-error]\nevent = "{event}"\nerrno = "5"\n{sector}once = "on"\n')
            backend=f'blkdebug:{config}:{path}'
        if faults() and fault_operation()=='Timeout' and nsid==1:
            from nvme_delay import Backend
            delayed=Backend(path,directory/'nvme-delay.jsonl')
            _BACKENDS[str(directory)]=delayed
            args += ['-blockdev',json.dumps({'driver':'nbd','node-name':'nvmedisk1','server':{'type':'unix','path':delayed.path}})]
        else:
            args += ['-drive', f'if=none,id=nvmedisk{nsid},format=raw,file={backend}']
        args += ['-device', f'nvme-ns,bus=nvme0,drive=nvmedisk{nsid},nsid={nsid},logical_block_size={block},physical_block_size={block}']
    (directory / 'nvme-fixture.json').write_text(json.dumps(records, indent=2) + '\n')
    return args

def valid_irq_counts(counts):
    waits,wakes,notifications=map(int,counts)
    return notifications>0 and wakes<=waits and wakes<=notifications

def verify(directory, serial):
    if not enabled():
        return {'enabled': False}
    close(directory)
    directory = Path(directory)
    records = json.loads((directory / 'nvme-fixture.json').read_text())
    if [(r['nsid'], r['block'], r['size']) for r in records] != [(n, b, SIZE) for n, b in FORMATS]:
        raise ValueError('NVMe fixture geometry differs')
    for record in records:
        nsid, block = record['nsid'], record['block']
        path = directory / f'nvme-{nsid}.raw'
        if path.stat().st_size != SIZE:
            raise ValueError('NVMe image size changed')
        with path.open('rb') as stream:
            digest = hashlib.file_digest(stream, 'sha256').hexdigest()
        if writes():
            expected = hashlib.sha256()
            for sector in range(SIZE//512):
                expected.update(final_sector(nsid, sector))
            if digest != expected.hexdigest():
                raise ValueError('NVMe final contents or adjacent data differ')
        elif digest != record['sha256']:
            raise ValueError('NVMe read-only probe changed media')
        for sector, length in ((0, block), ((SIZE - block) // 512, block), (0, 16384)):
            data = b''.join(pattern(nsid, sector + i) for i in range(length // 512))
            marker = f'NVMe read namespace={nsid} sector={sector} bytes={length} fnv64={fnv64(data)}'
            if serial.splitlines().count('AluminOS: browser-native ' + marker) != 1:
                raise ValueError('NVMe edge read missing or incorrect: ' + marker)
    previous = -1
    if writes():
        matches = re.findall(r'^AluminOS: browser-native NVMe write result=PASS cycles=32 writes=128 reads=128 flushes=64 depth=4 waits=(\d+) irq-wakes=(\d+) notifications=(\d+)$', serial, re.M)
        if len(matches)!=1 or not valid_irq_counts(matches[0]):
            raise ValueError('NVMe write/flush workload or IRQ evidence missing')
        matches = re.findall(r'^AluminOS: browser-native NVMe block result=PASS namespaces=2 writes=144 reads=144 flushes=16 offsets=8 lengths=9 waits=(\d+) irq-wakes=(\d+) notifications=(\d+)$', serial, re.M)
        if len(matches)!=1 or not valid_irq_counts(matches[0]):
            raise ValueError('NVMe common block/RMW evidence missing')
        if serial.splitlines().count('AluminOS: browser-native NVMe retirement result=PASS pending=1 joined-exit=1 stale-claims=0 namespaces=0')!=1:
            raise ValueError('NVMe failed-consumer retirement missing')
        if serial.splitlines().count('AluminOS: browser-native NVMe clients result=PASS namespaces=2 reads=12 writes=2 flushes=2 reclaims=2')!=1:
            raise ValueError('NVMe independent namespace clients did not pass')
    if faults() and fault_operation()=='Timeout':
        verify_delay(directory)
    recovered_irq_wakes=0
    if faults():
        markers=('NVMe flush fault result=PASS errors=1 reset=PASS',) if fault_operation()=='Flush' else (
            'NVMe recovery namespace=1 reset=PASS namespaces=2 replayed=0',
            f'NVMe fault result=PASS operation={fault_operation()} device-errors={0 if fault_operation()=="Cancel" else 1} closed-clients=1 independent-reads=1 independent-flushes=1')
        positions=[]
        for marker in markers:
            found=[i for i,line in enumerate(serial.splitlines()) if line=='AluminOS: browser-native '+marker]
            if len(found)!=1:
                raise ValueError('NVMe fault/recovery evidence missing or repeated')
            positions.append(found[0])
        if fault_operation()=='Cancel':
            admitted=[i for i,line in enumerate(serial.splitlines()) if line=='AluminOS: browser-native NVMe cancellation admitted=1 acquired=0']
            if len(admitted)!=1 or admitted[0]>=positions[0]:
                raise ValueError('NVMe cancellation must follow hardware admission and precede reset')
        recovered=re.findall(r'^AluminOS: browser-native NVMe recovered I/O namespace=9 waits=(\d+) irq-wakes=(\d+) notifications=(\d+)$',serial,re.M)
        if len(recovered)!=1 or not valid_irq_counts(recovered[0]):
            raise ValueError('NVMe recovered IRQ wakeup evidence missing or timer-only')
        recovered_irq_wakes=int(recovered[0][1])
        irq_line=next(i for i,line in enumerate(serial.splitlines()) if line.startswith('AluminOS: browser-native NVMe recovered I/O'))
        if fault_operation()=='Flush':
            positions.append(next(i for i,line in enumerate(serial.splitlines()) if line.startswith('AluminOS: browser-native NVMe write result=PASS')))
        if not positions[0]<irq_line<positions[1]:
            raise ValueError('NVMe recovered IRQ evidence outside recovery interval')
        clients=serial.splitlines().index('AluminOS: browser-native NVMe clients result=PASS namespaces=2 reads=12 writes=2 flushes=2 reclaims=2')
        if not positions[0]<positions[1]<clients:
            raise ValueError('NVMe recovery must precede independent progress and client success')
        previous=clients
    irq = re.findall(r'^AluminOS: browser-native NVMe IRQ waits=(\d+) irq-wakes=(\d+) other-wakes=(\d+) notifications=(\d+)$', serial, re.M)
    if len(irq) != 1 or not valid_irq_counts((irq[0][0],irq[0][1],irq[0][3])) or int(irq[0][2]) != 0 or irq[0][0] != irq[0][1]:
        raise ValueError('NVMe IRQ wakeup evidence missing or timer-only')
    for marker in ('NVMe probe result=PASS namespaces=2', 'NVMe shutdown result=Ok(()) service=Ok(())',
                   'NVMe DMA released bytes=20209664', 'NVMe service joined=1 result=PASS', 'system-shutdown completed'):
        positions = [i for i, line in enumerate(serial.splitlines()) if line == 'AluminOS: browser-native ' + marker]
        if len(positions) != 1 or positions[0] <= previous:
            raise ValueError('NVMe lifecycle missing or unordered: ' + marker)
        previous = positions[0]
    return {'enabled': True, 'namespaces': len(records), 'edge_reads': 4, 'media_unchanged': not writes(), 'media_verified': True,
            'write_cycles': 32 if writes() else 0, 'block_writes': 144 if writes() else 0, 'client_reads':12 if writes() else 0, 'client_writes':2 if writes() else 0, 'client_flushes':2 if writes() else 0, 'fault_recovery': faults(), 'fault_operation':fault_operation() if faults() else None, 'recovered_irq_wakes':recovered_irq_wakes, 'joined': True,
            'irq_wakes': int(irq[0][1]), 'irq_notifications': int(irq[0][3])}

def verify_delay(directory):
    events=[json.loads(line) for line in (Path(directory)/'nvme-delay.jsonl').read_text().splitlines()]
    if [event['event'] for event in events]!=['target-write','persisted-before-delay','delay-finished','disconnected']:
        raise ValueError('NVMe delayed write replayed, incomplete or backend failed')
    write,persisted,finished,_=events
    if write['offset']!=1024*512 or write['length']!=512 or not write['handle']==persisted['handle']==finished['handle']:
        raise ValueError('NVMe delayed write identity differs')
    if not write['time_ns']<=persisted['time_ns'] or finished['time_ns']-persisted['time_ns']<3_000_000_000:
        raise ValueError('NVMe delayed write was not held beyond request timeout')

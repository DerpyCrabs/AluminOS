import json
import os
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch
import nvme_fixture as f

class Fixture(unittest.TestCase):
    def test_write_request_is_explicit_and_duplicate_staging_is_rejected(self):
        with tempfile.TemporaryDirectory() as tmp:
            esp=Path(tmp);(esp/'limine.conf').write_text('/AluminOS\n')
            with patch.dict(os.environ, ALUMINOS_NVME='1'):
                f.stage_request(esp);self.assertFalse((esp/'nvme-write-request').exists())
            with patch.dict(os.environ, ALUMINOS_NVME='write'):
                f.stage_request(esp)
                self.assertEqual((esp/'nvme-write-request').read_bytes(),b'disposable-nvme-write-v1\n')
                self.assertIn('module_string: aluminos-nvme-write-v1',(esp/'limine.conf').read_text())
                with self.assertRaises(ValueError):f.stage_request(esp)

    def test_disabled_and_invalid_selection(self):
        with patch.dict(os.environ, ALUMINOS_NVME='0'):
            self.assertEqual(f.arguments(Path('/unused')), [])
            self.assertEqual(f.verify(Path('/unused'), ''), {'enabled': False})
        with patch.dict(os.environ, ALUMINOS_NVME='yes'):
            with self.assertRaises(ValueError): f.enabled()

    def test_disposable_media_and_independent_read_and_lifecycle_validation(self):
        with tempfile.TemporaryDirectory() as tmp, patch.dict(os.environ, ALUMINOS_NVME='1'), patch.object(f, 'SIZE', 32768):
            directory = Path(tmp)
            args = f.arguments(directory)
            self.assertIn('nvme,id=nvme0,serial=ALUMINOS-NVME-TEST,use-intel-id=off', args)
            self.assertTrue(any('nsid=9,logical_block_size=4096' in x for x in args))
            lines = []
            for nsid, block in f.FORMATS:
                for sector, length in ((0, block), ((f.SIZE-block)//512, block), (0, 16384)):
                    with (directory/f'nvme-{nsid}.raw').open('rb') as stream:
                        stream.seek(sector*512)
                        data = stream.read(length)
                    lines.append(f'NVMe read namespace={nsid} sector={sector} bytes={length} fnv64={f.fnv64(data)}')
            lines += ['NVMe IRQ waits=4 irq-wakes=4 other-wakes=0 notifications=4',
                      'NVMe probe result=PASS namespaces=2', 'NVMe shutdown result=Ok(()) service=Ok(())',
                      'NVMe DMA released bytes=20209664', 'NVMe service joined=1 result=PASS', 'system-shutdown completed']
            serial = '\n'.join('AluminOS: browser-native '+line for line in lines)
            self.assertTrue(f.verify(directory, serial)['media_unchanged'])
            for bad in (serial.replace('fnv64=', 'bad='), serial.replace(lines[-2], ''), serial+'\nAluminOS: browser-native '+lines[0],
                        serial.replace('irq-wakes=4 other-wakes=0 notifications=4','irq-wakes=0 other-wakes=4 notifications=0')):
                with self.assertRaises(ValueError): f.verify(directory, bad)
            with (directory/'nvme-9.raw').open('r+b') as stream:
                stream.seek(8192)
                stream.write(b'corruption')
            with self.assertRaisesRegex(ValueError, 'changed media'): f.verify(directory, serial)
            with self.assertRaises(FileExistsError): f.arguments(directory)

    def test_write_validator_requires_full_expected_media_and_real_workload(self):
        with tempfile.TemporaryDirectory() as tmp, patch.dict(os.environ,ALUMINOS_NVME='write'), patch.object(f,'SIZE',1048576):
            directory=Path(tmp);f.arguments(directory);lines=[]
            for nsid,block in f.FORMATS:
                for sector, length in ((0, block), ((f.SIZE-block)//512, block), (0, 16384)):
                    data=b''.join(f.pattern(nsid,sector+i) for i in range(length//512))
                    lines.append(f'NVMe read namespace={nsid} sector={sector} bytes={length} fnv64={f.fnv64(data)}')
                with (directory/f'nvme-{nsid}.raw').open('r+b') as stream:
                    stream.seek(641*512)
                    stream.write(bytes((nsid*19+i*7)%251 for i in range(9*512)))
                    stream.seek(128*512)
                    for slot in range(2):
                        stream.write(bytes((nsid*17+31*29+slot*7+i)%251 for i in range(8192)))
                    for offset in range(8):
                        stream.seek((256+33*offset)*512)
                        stream.write(bytes((nsid*17+offset*31+9*7+i)%251 for i in range(9*512)))
            lines+=['NVMe IRQ waits=4 irq-wakes=4 other-wakes=0 notifications=4',
                    'NVMe write result=PASS cycles=32 writes=128 reads=128 flushes=64 depth=4 waits=200 irq-wakes=200 notifications=200',
                    'NVMe block result=PASS namespaces=2 writes=144 reads=144 flushes=16 offsets=8 lengths=9 waits=300 irq-wakes=300 notifications=300',
                    'NVMe retirement result=PASS pending=1 joined-exit=1 stale-claims=0 namespaces=0',
                    'NVMe clients result=PASS namespaces=2 reads=12 writes=2 flushes=2 reclaims=2',
                    'NVMe probe result=PASS namespaces=2','NVMe shutdown result=Ok(()) service=Ok(())',
                    'NVMe DMA released bytes=20209664','NVMe service joined=1 result=PASS','system-shutdown completed']
            serial='\n'.join('AluminOS: browser-native '+line for line in lines)
            self.assertEqual(f.verify(directory,serial)['write_cycles'],32)
            fast=serial.replace('waits=200 irq-wakes=200','waits=0 irq-wakes=0').replace('waits=300 irq-wakes=300','waits=0 irq-wakes=0').replace('waits=4 irq-wakes=4','waits=0 irq-wakes=0')
            self.assertEqual(f.verify(directory,fast)['write_cycles'],32)
            with self.assertRaises(ValueError):f.verify(directory,serial.replace('flushes=64','flushes=0'))
            with self.assertRaises(ValueError):f.verify(directory,serial.replace('offsets=8','offsets=1'))
            with self.assertRaises(ValueError):f.verify(directory,serial.replace('reclaims=2','reclaims=0'))
            with self.assertRaises(ValueError):f.verify(directory,serial.replace('joined-exit=1','joined-exit=0'))
            with self.assertRaises(ValueError):f.verify(directory,serial.replace('NVMe DMA released bytes=20209664','NVMe DMA released bytes=0'))
            with patch.dict(os.environ,ALUMINOS_NVME='fault'):
                with self.assertRaisesRegex(ValueError,'fault/recovery'):f.verify(directory,serial)
                recovery='AluminOS: browser-native NVMe recovery namespace=1 reset=PASS namespaces=2 replayed=0'
                progress='AluminOS: browser-native NVMe fault result=PASS operation=Read device-errors=1 closed-clients=1 independent-reads=1 independent-flushes=1'
                irq='AluminOS: browser-native NVMe recovered I/O namespace=9 waits=1 irq-wakes=1 notifications=1'
                qualified=serial.replace('AluminOS: browser-native NVMe clients',recovery+'\n'+irq+'\n'+progress+'\nAluminOS: browser-native NVMe clients')
                self.assertTrue(f.verify(directory,qualified)['fault_recovery'])
                self.assertTrue(f.verify(directory,qualified.replace('waits=1 irq-wakes=1 notifications=1','waits=0 irq-wakes=0 notifications=1'))['fault_recovery'])
                for bad in (qualified.replace('replayed=0','replayed=1'),qualified+'\n'+recovery,qualified.replace(recovery+'\n'+irq+'\n'+progress,progress+'\n'+irq+'\n'+recovery),qualified.replace(irq,''),qualified.replace('waits=1 irq-wakes=1 notifications=1','waits=1 irq-wakes=0 notifications=0'),qualified.replace('waits=1 irq-wakes=1 notifications=1','waits=1 irq-wakes=2 notifications=2'),qualified.replace(recovery+'\n'+irq+'\n'+progress+'\n','')+'\n'+recovery+'\n'+irq+'\n'+progress):
                    with self.assertRaises(ValueError):f.verify(directory,bad)
            with patch.dict(os.environ,ALUMINOS_NVME='cancel'):
                admission='AluminOS: browser-native NVMe cancellation admitted=1 acquired=0'
                cancel_serial=qualified.replace('operation=Read device-errors=1','operation=Cancel device-errors=0').replace(recovery,admission+'\n'+recovery)
                self.assertEqual(f.verify(directory,cancel_serial)['fault_operation'],'Cancel')
                for bad in (cancel_serial.replace(admission,''),cancel_serial.replace('acquired=0','acquired=1'),cancel_serial+'\n'+admission):
                    with self.assertRaises(ValueError):f.verify(directory,bad)
            with patch.dict(os.environ,ALUMINOS_NVME='write-fault'):
                write_serial=qualified.replace('operation=Read','operation=Write')
                self.assertEqual(f.verify(directory,write_serial)['fault_operation'],'Write')
                with self.assertRaises(ValueError):f.verify(directory,qualified)
                with (directory/'nvme-1.raw').open('r+b') as stream:
                    stream.seek(1024*512);stream.write(bytes([0xa7])*512)
                with self.assertRaisesRegex(ValueError,'adjacent data'):f.verify(directory,write_serial)
                with (directory/'nvme-1.raw').open('r+b') as stream:
                    stream.seek(1024*512);stream.write(f.pattern(1,1024))
            with patch.dict(os.environ,ALUMINOS_NVME='flush-fault'):
                marker='AluminOS: browser-native NVMe flush fault result=PASS errors=1 reset=PASS'
                flush_serial=serial.replace('AluminOS: browser-native NVMe write result',marker+'\n'+irq+'\nAluminOS: browser-native NVMe write result')
                with self.assertRaisesRegex(ValueError,'adjacent data'):f.verify(directory,flush_serial)
                with (directory/'nvme-1.raw').open('r+b') as stream:
                    stream.seek(1024*512);stream.write(bytes([0xa7])*512)
                self.assertEqual(f.verify(directory,flush_serial)['fault_operation'],'Flush')
                for bad in (flush_serial.replace(marker,''),flush_serial.replace(irq,''),flush_serial+'\n'+marker):
                    with self.assertRaises(ValueError):f.verify(directory,bad)
                with (directory/'nvme-1.raw').open('r+b') as stream:
                    stream.seek(1024*512);stream.write(f.pattern(1,1024))
            with patch.dict(os.environ,ALUMINOS_NVME='timeout'):
                timeout_serial=qualified.replace('operation=Read','operation=Timeout')
                events=[dict(event='target-write',offset=1024*512,length=512,handle=7,time_ns=10),
                        dict(event='persisted-before-delay',handle=7,time_ns=20),
                        dict(event='delay-finished',handle=7,time_ns=3_000_000_020),
                        dict(event='disconnected',time_ns=3_000_000_030)]
                log=directory/'nvme-delay.jsonl'
                def save(items):log.write_text(''.join(json.dumps(event)+'\n' for event in items))
                save(events)
                with (directory/'nvme-1.raw').open('r+b') as stream:
                    stream.seek(1024*512);stream.write(bytes([0xa7])*512)
                self.assertEqual(f.verify(directory,timeout_serial)['fault_operation'],'Timeout')
                for bad in (events+[events[0]],events[:-1],[events[0],events[1],dict(events[2],time_ns=21),events[3]],
                            [dict(events[0],length=4096),*events[1:]]):
                    save(bad)
                    with self.assertRaises(ValueError):f.verify_delay(directory)
                with (directory/'nvme-1.raw').open('r+b') as stream:
                    stream.seek(1024*512);stream.write(f.pattern(1,1024))
            with (directory/'nvme-1.raw').open('r+b') as stream:
                stream.seek(640*512);stream.write(b'neighbor corruption')
            with self.assertRaisesRegex(ValueError,'adjacent data'):f.verify(directory,serial)

    def test_fault_selection_stages_matching_request_and_one_shot_backend(self):
        with tempfile.TemporaryDirectory() as tmp, patch.dict(os.environ,ALUMINOS_NVME='fault'), patch.object(f,'SIZE',32768):
            directory=Path(tmp);(directory/'limine.conf').write_text('/AluminOS\n')
            f.stage_request(directory)
            self.assertEqual((directory/'nvme-write-request').read_bytes(),b'disposable-nvme-fault-v1\n')
            args=f.arguments(directory)
            self.assertEqual(sum('file=blkdebug:' in arg for arg in args),1)
            self.assertIn(f'if=none,id=nvmedisk1,format=raw,file=blkdebug:{directory}/nvme-blkdebug.conf:{directory}/nvme-1.raw',args)
            self.assertEqual((directory/'nvme-blkdebug.conf').read_text(),'[inject-error]\nevent = "read_aio"\nerrno = "5"\nsector = "1024"\nonce = "on"\n')

    def test_write_fault_uses_write_event_and_distinct_request(self):
        with tempfile.TemporaryDirectory() as tmp, patch.dict(os.environ,ALUMINOS_NVME='write-fault'), patch.object(f,'SIZE',32768):
            directory=Path(tmp);(directory/'limine.conf').write_text('/AluminOS\n')
            f.stage_request(directory);args=f.arguments(directory)
            self.assertEqual((directory/'nvme-write-request').read_bytes(),b'disposable-nvme-write-fault-v1\n')
            self.assertEqual(sum('file=blkdebug:' in arg for arg in args),1)
            self.assertEqual((directory/'nvme-blkdebug.conf').read_text(),'[inject-error]\nevent = "write_aio"\nerrno = "5"\nsector = "1024"\nonce = "on"\n')

    def test_flush_fault_is_unrestricted_by_sector_and_explicit(self):
        with tempfile.TemporaryDirectory() as tmp, patch.dict(os.environ,ALUMINOS_NVME='flush-fault'), patch.object(f,'SIZE',32768):
            directory=Path(tmp);(directory/'limine.conf').write_text('/AluminOS\n')
            f.stage_request(directory);f.arguments(directory)
            self.assertEqual((directory/'nvme-write-request').read_bytes(),b'disposable-nvme-flush-fault-v1\n')
            self.assertEqual((directory/'nvme-blkdebug.conf').read_text(),'[inject-error]\nevent = "flush_to_disk"\nerrno = "5"\nonce = "on"\n')

    def test_cancel_uses_regular_backend_and_explicit_request(self):
        with tempfile.TemporaryDirectory() as tmp, patch.dict(os.environ,ALUMINOS_NVME='cancel'), patch.object(f,'SIZE',32768):
            directory=Path(tmp);(directory/'limine.conf').write_text('/AluminOS\n')
            f.stage_request(directory);args=f.arguments(directory)
            self.assertEqual((directory/'nvme-write-request').read_bytes(),b'disposable-nvme-cancel-v1\n')
            self.assertFalse(any('blkdebug' in arg for arg in args))
            self.assertFalse((directory/'nvme-blkdebug.conf').exists())

    def test_timeout_backend_is_owned_and_closed(self):
        with tempfile.TemporaryDirectory() as tmp, patch.dict(os.environ,ALUMINOS_NVME='timeout'), patch.object(f,'SIZE',1048576):
            directory=Path(tmp);(directory/'limine.conf').write_text('/AluminOS\n')
            try:
                f.stage_request(directory);args=f.arguments(directory)
                self.assertEqual((directory/'nvme-write-request').read_bytes(),b'disposable-nvme-timeout-v1\n')
                node=json.loads(args[args.index('-blockdev')+1])
                self.assertEqual(node['driver'],'nbd');self.assertEqual(node['node-name'],'nvmedisk1')
                sock=Path(node['server']['path']);self.assertTrue(sock.exists())
                self.assertFalse(any('blkdebug' in arg for arg in args))
            finally:f.close(directory)
            self.assertFalse(sock.exists());f.close(directory)

    def test_both_runners_require_complete_unique_probe_before_interaction(self):
        marker='AluminOS: browser-native NVMe probe result=PASS namespaces=2'
        with patch.dict(os.environ,ALUMINOS_NVME='0'):
            self.assertTrue(f.probe_ready(''))
        for mode in ('1','write','fault','write-fault','flush-fault','cancel','timeout'):
            with self.subTest(mode=mode),patch.dict(os.environ,ALUMINOS_NVME=mode):
                for incomplete in ('','shell-start status=0',marker[:-1],marker+' incomplete'):
                    self.assertFalse(f.probe_ready(incomplete))
                self.assertTrue(f.probe_ready('shell-start status=0\r\n'+marker+'\r\n'))
                with self.assertRaises(ValueError):f.probe_ready(marker+'\n'+marker)

class IrqCounts(unittest.TestCase):
    def test_delivered_irq_before_sleep_is_valid(self):
        self.assertTrue(f.valid_irq_counts(('0','0','4')))
        self.assertTrue(f.valid_irq_counts(('4','4','4')))
        for counts in [('0','0','0'),('1','2','2'),('2','2','1')]:
            self.assertFalse(f.valid_irq_counts(counts))

if __name__ == '__main__': unittest.main()

import json
from pathlib import Path
import tempfile
from unittest.mock import patch
import struct
import unittest
import trace_reader as trace

class Ring(unittest.TestCase):
    def test_block_read_phases_preserve_sector_and_payload_size(self):
        data=self.image(5)
        for i in range(5):
            struct.pack_into('<7Q',data,48+i*56,i+1,900+i,87,i+1,123456,131072,i+1)
        rows=trace.decode(data)['events']
        self.assertEqual([r['kind'] for r in rows],['block-read-phase']*5)
        self.assertEqual([r['view'] for r in rows],list(range(1,6)))
        self.assertEqual([r['operation'] for r in rows],[123456]*5)
        self.assertEqual([r['detail'] for r in rows],[131072]*5)
    def test_metadata_boundaries_keep_operation_and_completion_mode(self):
        data=self.image(4)
        for i,kind in enumerate((83,84,85,86)):
            struct.pack_into('<7Q',data,48+i*56,i+1,900+i,kind,2,73,2 if kind==86 else 0,i+1)
        rows=trace.decode(data)['events']
        self.assertEqual([r['kind'] for r in rows],['file-metadata-start','file-metadata-admitted','file-metadata-inline-end','file-metadata-reply'])
        self.assertEqual([r['operation'] for r in rows],[73]*4)
        self.assertEqual([r['detail'] for r in rows],[0,0,0,2])

    def test_file_read_boundaries_preserve_request_identity(self):
        data=self.image(3)
        for i,kind in enumerate((80,81,82)):
            struct.pack_into('<7Q',data,48+i*56,i+1,900+i,kind,18254423,42,21696 if kind==80 else int(kind==82),i+1)
        rows=trace.decode(data)['events']
        self.assertEqual([r['kind'] for r in rows],['file-read-start','file-read-reply','file-read-copied'])
        self.assertEqual([r['operation'] for r in rows],[42]*3)
        self.assertEqual([r['view'] for r in rows],[18254423]*3)
        self.assertEqual([r['detail'] for r in rows],[21696,0,1])
        struct.pack_into('<Q',data,48+16,999)
        with self.assertRaisesRegex(ValueError,'unknown trace kind 999'):trace.decode(data)

    def image(self,sequence=1,capacity=4096):
        data=bytearray(48+capacity*56);struct.pack_into('<6Q',data,0,trace.MAGIC,1,capacity,56,sequence,0)
        return data
    def test_completed_partial_and_concurrent_append(self):
        data=self.image()
        struct.pack_into('<7Q',data,48,1,900,9,4,22,0,1)
        self.assertEqual(trace.decode(data)['events'][0]['kind'],'presented')
        struct.pack_into('<7Q',data,104,0,1000,9,4,23,0,2)
        result=trace.decode(data);self.assertEqual(len(result['events']),1);self.assertEqual(result['torn_offsets'],[104])
        struct.pack_into('<7Q',data,104,2,1000,9,4,23,0,2)
        self.assertEqual(len(trace.decode(data)['events']),1)
    def test_scanout_phases_preserve_frame_and_gpu_clock_domain(self):
        data=self.image(5)
        for i,kind in enumerate(range(25,30)):
            detail=987654321 if kind==29 else 0
            struct.pack_into('<7Q',data,48+i*56,i+1,100+i*10,kind,2,37,detail,i+1)
        rows=trace.decode(data)['events']
        self.assertEqual([r['kind'] for r in rows],['scanout-stage-start','scanout-stage-end','scanout-copy-end','scanout-submitted','scanout-begun'])
        self.assertTrue(all(r['view']==2 and r['operation']==37 for r in rows))
        self.assertEqual(rows[-1]['guest_ns'],140)
        self.assertEqual(rows[-1]['detail'],987654321)

    def test_copy_breakdown_and_performance_lease_decode(self):
        data=self.image(5)
        for i,kind in enumerate(range(30,35)):
            struct.pack_into('<7Q',data,48+i*56,i+1,100+i,kind,2,37,900+i,i+1)
        rows=trace.decode(data)['events']
        self.assertEqual([r['kind'] for r in rows],['copy-queue-ns','copy-fence-ns','copy-drain-ns','copy-verify-ns','performance-lease'])
        self.assertEqual([r['detail'] for r in rows],list(range(900,905)))

    def test_firmware_wait_is_distinct_from_overlapped_request_lifetime(self):
        data=self.image(2)
        for i,(kind,duration) in enumerate([(34,16000000),(39,12000)]):
            struct.pack_into('<7Q',data,48+i*56,i+1,900,kind,0,0,duration,i+1)
        rows=trace.decode(data)['events']
        self.assertEqual([(r['kind'],r['detail']) for r in rows],
                         [('performance-lease',16000000),('performance-wait',12000)])

    def test_wrap_never_accepts_old_slot_or_wrong_abi(self):
        data=self.image(4097)
        struct.pack_into('<7Q',data,48,1,900,9,4,22,0,1)
        self.assertEqual(trace.decode(data)['events'],[])
        for changed in (data[:-1],b'bad',b'wrong!!!'+data[8:]):
            with self.assertRaises(ValueError):trace.decode(changed)

class DeferredCollection(unittest.TestCase):
    class Session:
        def __init__(self,images):self.images=iter(images);self.serial_reads=0;self.address=4096
        def serial(self):
            self.serial_reads+=1
            return f'AluminOS: UX-TRACE v=1 physical={self.address:#x} bytes={48+4096*56}\n'
        def call(self,command,arguments):
            assert command=='pmemsave'
            Path(arguments['filename']).write_bytes(next(self.images))
    def directory(self):
        parent=Path(__file__).resolve().parents[2]/'target/deferred-trace-tests'
        parent.mkdir(parents=True,exist_ok=True)
        return Path(tempfile.mkdtemp(dir=parent))
    def snapshots(self):
        images=[]
        for sequence in [1,2,3]:
            data=Ring().image(sequence)
            for i in range(sequence):struct.pack_into('<7Q',data,48+i*56,i+1,900+i,9,4,22,0,i+1)
            images.append(data)
        return images
    def test_deferred_replay_matches_immediate_without_decoding_during_input(self):
        immediate=trace.Collector(self.Session(self.snapshots()),self.directory())
        for _ in range(3):immediate.collect(force=True)
        session=self.Session(self.snapshots());deferred=trace.Collector(session,self.directory())
        deferred.collect(force=True)
        before=(deferred.output/'events.jsonl').read_bytes()
        with patch.object(trace,'decode',side_effect=AssertionError('decode during input')):
            deferred.collect(force=True,defer=True);deferred.collect(force=True,defer=True)
        self.assertEqual(session.serial_reads,1)
        self.assertEqual((deferred.output/'events.jsonl').read_bytes(),before)
        self.assertEqual(len(deferred.pending),2)
        deferred.flush()
        self.assertEqual((deferred.output/'events.jsonl').read_bytes(),(immediate.output/'events.jsonl').read_bytes())
        self.assertEqual(deferred.seen,{1,2,3});self.assertEqual(deferred.sequence,3)
        deferred.flush();self.assertEqual(len((deferred.output/'reads.jsonl').read_text().splitlines()),3)
        self.assertEqual(len((deferred.output/'captures.jsonl').read_text().splitlines()),3)
    def test_final_collection_flushes_and_revalidates_identity(self):
        session=self.Session(self.snapshots());collector=trace.Collector(session,self.directory())
        collector.collect(force=True);collector.collect(force=True,defer=True);collector.collect(force=True)
        self.assertEqual(collector.sequence,3);self.assertFalse(collector.pending);self.assertEqual(session.serial_reads,2)
        session.address=8192
        with self.assertRaisesRegex(ValueError,'identity changed'):collector.collect(force=True)
        with patch.object(session,'serial',return_value=''):
            with self.assertRaisesRegex(ValueError,'disappeared'):collector.collect(force=True)
    def test_live_serial_requires_complete_descriptor_line(self):
        for ending in ['\n','\r\n']:
            session=self.Session(self.snapshots());collector=trace.Collector(session,self.directory())
            line=session.serial().rstrip('\n')+ending
            for split in range(len(line)):
                with patch.object(session,'serial',return_value=line[:split]):
                    collector.collect(force=True)
                self.assertIsNone(collector.descriptor)
                self.assertEqual(collector.index,0)
            with patch.object(session,'serial',return_value=line):collector.collect(force=True)
            self.assertEqual(collector.index,1)
            self.assertEqual(collector.descriptor,(4096,48+4096*56))
            with patch.object(session,'serial',return_value=line.replace('bytes=229424','bytes=229')):
                with self.assertRaisesRegex(ValueError,'invalid guest trace extent'):collector.collect(force=True)
    def test_replay_preserves_wrap_gaps_torn_records_and_drop_counters(self):
        wrapped=Ring().image(4097)
        struct.pack_into('<Q',wrapped,40,7)
        struct.pack_into('<7Q',wrapped,48,4097,5000,9,4,22,0,4097)
        struct.pack_into('<7Q',wrapped,104,2,1000,9,4,22,0,4098)
        session=self.Session([self.snapshots()[0],wrapped]);collector=trace.Collector(session,self.directory())
        collector.collect(force=True);collector.collect(force=True,defer=True);collector.flush()
        self.assertEqual(collector.seen,{1,4097})
        self.assertEqual(collector.sequence-len(collector.seen),4095)
        receipts=[json.loads(line) for line in (collector.output/'reads.jsonl').read_text().splitlines()]
        self.assertEqual(receipts[-1]['dropped'],7);self.assertEqual(receipts[-1]['torn_offsets'],[104])

    def test_bad_deferred_snapshot_is_retained_and_rejected(self):
        session=self.Session([self.snapshots()[0],b'corrupt']);collector=trace.Collector(session,self.directory())
        collector.collect(force=True);collector.collect(force=True,defer=True)
        with self.assertRaises(ValueError):collector.flush()
        self.assertEqual((collector.output/'ring-0001.bin').read_bytes(),b'corrupt')
        self.assertEqual(collector.sequence,1);self.assertEqual(len(collector.pending),1)

    def test_task_wake_burst_is_captured_before_ring_wrap(self):
        for capacity,rate in [(4096,8000),(16384,24000)]:
            with self.subTest(capacity=capacity,rate=rate):
                clock=[0]
                class BusySession(self.Session):
                    def __init__(self):self.address=4096;self.serial_reads=0
                    def serial(self):
                        return f'AluminOS: UX-TRACE v=1 physical={self.address:#x} bytes={48+capacity*56}\n'
                    def call(self,command,arguments):
                        self.assert_command=command
                        sequence=clock[0]*rate//1_000_000_000
                        data=Ring().image(sequence,capacity)
                        for seq in range(max(1,sequence-capacity+1),sequence+1):
                            struct.pack_into('<7Q',data,48+((seq-1)%capacity)*56,seq,seq,38,0,2,1,seq)
                        Path(arguments['filename']).write_bytes(data)
                collector=trace.Collector(BusySession(),self.directory())
                with patch.object(trace.time,'monotonic_ns',side_effect=lambda:clock[0]):
                    collector.collect(force=True,defer=True)
                    for tick in range(1,201):
                        clock[0]=tick*10_000_000;collector.collect(defer=True)
                    collector.collect(force=True)
                self.assertEqual(collector.seen,set(range(1,rate*2+1)))
if __name__=='__main__':unittest.main()

import struct
import unittest
import trace_reader as trace

class Ring(unittest.TestCase):
    def image(self,sequence=1):
        data=bytearray(48+4096*56);struct.pack_into('<6Q',data,0,trace.MAGIC,1,4096,56,sequence,0)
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

if __name__=='__main__':unittest.main()

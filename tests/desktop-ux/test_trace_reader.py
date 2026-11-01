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
    def test_wrap_never_accepts_old_slot_or_wrong_abi(self):
        data=self.image(4097)
        struct.pack_into('<7Q',data,48,1,900,9,4,22,0,1)
        self.assertEqual(trace.decode(data)['events'],[])
        for changed in (data[:-1],b'bad',b'wrong!!!'+data[8:]):
            with self.assertRaises(ValueError):trace.decode(changed)

if __name__=='__main__':unittest.main()

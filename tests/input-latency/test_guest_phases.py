import unittest
from guest_phases import correlate_guest

class GuestPhases(unittest.TestCase):
    def fixture(self):
        serial='''physical-input ns=10 events=[Key { key: Us('a'), state: Pressed }]
physical-input ns=20 events=[Key { key: Backspace, state: Pressed }]
physical-input ns=100 events=[Key { key: Us('a'), state: Pressed }]
input-latency stage=paint-complete ns=120 handle=1
input-latency stage=flush-issued ns=130 resource=3 rect=0,0,32,32
physical-input ns=200 events=[Scroll { axis: Y, steps: 1 }]
input-latency stage=paint-complete ns=240 handle=2
input-latency stage=flush-issued ns=250 resource=3 rect=0,0,32,32
'''
        trace=[dict(line=i,event='virtio_gpu_cmd_res_flush',resource=3,rect=[0,0,32,32]) for i in (1,2,3)]
        samples=[dict(kind=k,accepted=True,candidate_lines=[line],input_index=line,latency_us=999999) for k,line in [('key',2),('wheel',3)]]
        return serial,trace,samples
    def test_uses_guest_intervals_and_ordered_host_flush_identity(self):
        rows=correlate_guest(*self.fixture())
        self.assertEqual(rows[0]['receipt_to_paint_ns'],20)
        self.assertEqual(rows[0]['paint_to_flush_ns'],10)
        self.assertEqual(rows[1]['receipt_to_flush_ns'],50)
    def test_missing_receipt_or_flush_and_ambiguous_paint_fail(self):
        serial,trace,samples=self.fixture()
        for bad in (serial.replace('ns=200','bad=200'),
                    serial.replace('rect=0,0,32,32','rect=1,0,32,32',1),
                    serial.replace('ns=240 handle=2','ns=240 handle=2\ninput-latency stage=paint-complete ns=241 handle=3')):
            with self.assertRaises(ValueError):correlate_guest(bad,trace,samples)

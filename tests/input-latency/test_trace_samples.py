import unittest
from trace_samples import parse_trace, correlate, summary

INPUT = '1@100.000000:qmp_enter_input_send_event {"events":[{"type":"key","data":{"down":true,"key":{"type":"qcode","data":"a"}}}]}'
CARET = '1@100.001000:virtio_gpu_cmd_res_flush res 0x3, w 32, h 32, x 32, y 128'
MARKER = '1@100.020000:virtio_gpu_cmd_res_flush res 0x3, w 32, h 32, x 0, y 32'

class Correlation(unittest.TestCase):
    def trial(self, end=3):
        return dict(kind='key',input_index=0,capture_trace_begin=end,capture_trace_end=end,
                    marker_point=[12,48],expected_sequence=1)
    def test_caret_does_not_become_photon(self):
        rows=parse_trace('\n'.join([INPUT,CARET,MARKER]))
        result=correlate(rows,self.trial(),(1,0,64))
        self.assertTrue(result['accepted'])
        self.assertEqual(result['latency_us'],20000)
    def test_ambiguous_flushes_are_not_cherry_picked(self):
        rows=parse_trace('\n'.join([INPUT,MARKER,MARKER]))
        self.assertFalse(correlate(rows,self.trial(),(1,0,64))['accepted'])
    def test_capture_race_and_wrong_sequence_reject(self):
        rows=parse_trace('\n'.join([INPUT,CARET,MARKER]))
        trial=self.trial();trial['capture_trace_begin']=2
        self.assertFalse(correlate(rows,trial,(1,0,64))['accepted'])
        self.assertFalse(correlate(rows,self.trial(),(2,0,64))['accepted'])
    def test_verified_unchanged_capture_excludes_earlier_full_flush(self):
        rows=parse_trace('\n'.join([INPUT,MARKER,MARKER.replace('020000','120000')]))
        trial=self.trial();trial.update(before_rgb=[0,0,0],unchanged_captures=[{'capture_trace_begin':2,'capture_trace_end':2}])
        result=correlate(rows,trial,(1,0,64),[(0,0,0)])
        self.assertTrue(result['accepted']);self.assertEqual(result['latency_us'],120000)
        with self.assertRaises(ValueError):correlate(rows,trial,(1,0,64))
        with self.assertRaises(ValueError):correlate(rows,trial,(1,0,64),[(1,0,64)])
    def test_clock_regression_fails_closed(self):
        with self.assertRaises(ValueError):parse_trace('\n'.join([MARKER,INPUT]))
    def test_nearest_rank_and_incomplete_counts(self):
        rows=[dict(kind='key',accepted=True,latency_us=n) for n in range(1,201)]
        report=summary(rows)
        self.assertEqual((report['key']['p50_us'],report['key']['p99_us']),(100,198))
        self.assertTrue(report['key']['complete']);self.assertFalse(report['wheel']['complete'])

if __name__=='__main__':unittest.main()

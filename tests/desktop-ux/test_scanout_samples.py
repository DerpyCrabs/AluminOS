import unittest
from scanout_samples import PHASES,summarize,distribution,source_descriptor

class Samples(unittest.TestCase):
    def frame(self,number=1,start=100,stamp=999):
        return [dict(kind=k,view=0,operation=number,guest_ns=start+t,detail=stamp if i==4 else 0)
                for i,(k,t) in enumerate(zip(PHASES,(0,10,30,35,50)))]
    def test_phases_intervals_and_clock_domains(self):
        result=summarize(self.frame()+self.frame(2,200,1999))
        self.assertEqual(result['frames'][0]['stage_ns'],10)
        self.assertEqual(result['frames'][0]['copy_ns'],20)
        self.assertEqual(result['frames'][0]['wait_ns'],15)
        self.assertEqual(result['outputs']['0']['observed_interval_ns']['max'],100)
        self.assertEqual(result['outputs']['0']['gpu_delta_ticks']['max'],1000)
    def test_partial_duplicate_and_missing_are_not_counted_as_complete(self):
        rows=self.frame()+self.frame(2,200,1999)[:-1]+self.frame(3,300,2999)
        result=summarize(rows)
        self.assertEqual(len(result['incomplete']),1)
        self.assertEqual(result['outputs']['0']['missing_frames'],1)
        self.assertIsNone(result['outputs']['0']['observed_interval_ns'])
        self.assertEqual(len(summarize(self.frame()+self.frame())['incomplete']),1)
    def test_source_capture_requires_complete_latest_frame_and_valid_extent(self):
        rows=self.frame()
        rows += [dict(kind=kind,view=0,operation=1,guest_ns=125,detail=value) for kind,value in
                 [('scanout-source-address',0x100000),('scanout-source-extent',(1920<<32)|1080),
                  ('scanout-source-storage',(7680<<32)|8294400)]]
        self.assertEqual(source_descriptor(rows)['width'],1920)
        with self.assertRaises(ValueError):source_descriptor(rows+self.frame(2,200,1999)[:1])
        with self.assertRaises(ValueError):source_descriptor(rows+rows[-1:])
        rows[-3]['detail']=1
        with self.assertRaises(ValueError):source_descriptor(rows)

    def test_copy_and_firmware_costs_are_separate_from_clock_timestamps(self):
        rows=self.frame()+[dict(kind='copy-fence-ns',view=0,operation=1,guest_ns=140,detail=17),
                           dict(kind='performance-wait',view=0,operation=0,guest_ns=99,detail=3),
                           dict(kind='performance-lease',view=0,operation=0,guest_ns=99,detail=20)]
        result=summarize(rows)
        self.assertEqual(result['outputs']['0']['copy_phases_ns']['copy-fence-ns']['max'],17)
        self.assertEqual(result['performance_lease_ns']['max'],20)
        self.assertEqual(result['performance_wait_ns']['max'],3)
        with self.assertRaises(ValueError):summarize(rows+[rows[-3]])

    def test_clock_regression_rejected_and_percentiles_keep_outliers(self):
        with self.assertRaises(ValueError):summarize(self.frame()+self.frame(2,200,998))
        rows=self.frame();rows[2]['guest_ns']=1
        with self.assertRaises(ValueError):summarize(rows)
        self.assertEqual(distribution([1]*99+[100])['max'],100)
        self.assertEqual(distribution([1]*99+[100])['p99'],1)

if __name__=='__main__':unittest.main()

import unittest
from gpu_paint_samples import summarize

class PaintTiming(unittest.TestCase):
    def events(self):
        items=[(0,'task-running',0,8,1),(10,'gpu-paint-begin',1,1,8),
               (20,'task-running',0,8,0),(70,'task-running',0,8,1),
               (90,'gpu-paint-submitted',1,1,0),(100,'task-running',0,8,0),
               (120,'task-running',0,8,1),(130,'gpu-paint-ready',1,1,3),
               (140,'task-running',0,8,0)]
        return [dict(sequence=i+1,guest_ns=ns,kind=k,view=v,operation=o,detail=d) for i,(ns,k,v,o,d) in enumerate(items)]
    def test_cpu_preemption_is_separate_from_gpu_readiness(self):
        d=summarize(self.events());f=d['frames'][0]
        self.assertEqual((f['record_wall_ns'],f['scheduled_record_ns'],f['ready_observation_ns'],f['polls']),(80,30,40,3))
        self.assertIn('not pure GPU hardware time',d['scope'])
    def test_cancelled_and_partial_images_are_not_successes(self):
        rows=self.events();rows[7]['kind']='gpu-paint-cancelled';d=summarize(rows)
        self.assertFalse(d['frames']);self.assertEqual(len(d['cancelled']),1)
        d=summarize(self.events()[:5]);self.assertFalse(d['frames']);self.assertEqual(len(d['incomplete']),1)
    def test_corrupt_phase_identity_order_and_counters_are_rejected(self):
        for index,field,value in [(7,'guest_ns',80),(7,'detail',0),(1,'detail',0),(1,'view',0),(4,'kind','gpu-paint-begin')]:
            rows=self.events();rows[index][field]=value
            with self.subTest(field=field,value=value),self.assertRaises(ValueError):summarize(rows)
        rows=[e for e in self.events() if e['kind']!='task-running']
        with self.assertRaises(ValueError):summarize(rows)
    def test_missing_scheduler_event_cannot_silently_change_cpu_time(self):
        rows=self.events();del rows[2]
        with self.assertRaises(ValueError):summarize(rows)

    def test_unrelated_producer_timestamp_can_precede_publication(self):
        rows=self.events()
        rows.insert(3,dict(sequence=0,guest_ns=15,kind='file-read-start',view=0,operation=12,detail=4096))
        for i,row in enumerate(rows):row['sequence']=i+1
        self.assertEqual(summarize(rows)['frames'][0]['scheduled_record_ns'],30)
        rows[4]['guest_ns']=10
        with self.assertRaises(ValueError):summarize(rows)

    def test_open_scheduler_interval_at_capture_end_is_accounted(self):
        rows=self.events()[:5];rows.append(dict(sequence=6,guest_ns=95,kind='gpu-paint-ready',view=1,operation=1,detail=1))
        self.assertEqual(summarize(rows)['frames'][0]['scheduled_record_ns'],30)

if __name__=='__main__':unittest.main()

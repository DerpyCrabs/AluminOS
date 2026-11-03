import unittest
from unittest.mock import patch
import scanout_capture as capture


class Capture(unittest.TestCase):
    def rows(self,complete):
        rows=[dict(kind=k,view=0,operation=1,guest_ns=i,detail=v) for i,(k,v) in enumerate([
            ('scanout-source-address',0x100000),('scanout-source-extent',(64<<32)|64),
            ('scanout-source-storage',(256<<32)|16384),('scanout-stage-start',0),
            ('scanout-stage-end',0),('scanout-begun',100)])]
        rows += [dict(kind=k,view=0,operation=2,guest_ns=10+i,detail=200 if i==2 else 0)
                 for i,k in enumerate(['scanout-stage-start','scanout-stage-end','scanout-begun'][:3 if complete else 1])]
        return [dict(r,sequence=i+1) for i,r in enumerate(rows)]

    def run_capture(self,observations,**kwargs):
        calls=[];receipts=[];iterator=iter(observations)
        class Qmp:
            def call(self,name):calls.append(name)
        with patch.object(capture.time,'sleep'):
            result=capture.completed_source(Qmp(),lambda:next(iterator),receipts.append,**kwargs)
        return result,calls,receipts

    def test_retry_retains_failed_attempt_and_returns_only_completed_source(self):
        (events,descriptor),calls,receipts=self.run_capture([self.rows(False),self.rows(True)])
        self.assertEqual(calls,['stop','cont','stop'])
        self.assertEqual([r['ready'] for r in receipts],[False,True])
        self.assertEqual(descriptor['frame'],2)
        self.assertEqual(events,self.rows(True))

    def test_finished_source_stays_paused_without_retry(self):
        _,calls,receipts=self.run_capture([self.rows(True)])
        self.assertEqual(calls,['stop']);self.assertTrue(receipts[0]['ready'])

    def test_corruption_is_not_treated_as_a_busy_source(self):
        for field in ['extent','chronology']:
            rows=self.rows(True)
            if field=='extent':rows[0]['detail']=1
            else:rows[-1]['guest_ns']=0
            with self.assertRaises(ValueError):self.run_capture([rows])

    def test_attempt_limit_and_deadline_both_bound_capture(self):
        with patch.object(capture.time,'monotonic',return_value=0):
            with self.assertRaises(TimeoutError):self.run_capture([self.rows(False)]*2,attempts=2)
        with patch.object(capture.time,'monotonic',side_effect=[0,6]):
            with self.assertRaises(TimeoutError):self.run_capture([self.rows(False)])


if __name__=='__main__':unittest.main()

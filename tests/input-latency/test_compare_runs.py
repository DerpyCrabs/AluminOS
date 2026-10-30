import unittest
from compare_runs import compare
from trace_samples import summary


def report(key,wheel):
    samples=[dict(kind=kind,input_index=i+offset,accepted=True,latency_us=value)
             for kind,value,offset in [('key',key,0),('wheel',wheel,200)] for i in range(200)]
    return dict(endpoint='QEMU resource_flush marker proxy',clock='host gettimeofday, microseconds',
                samples=samples,summary=summary(samples))

class RepeatedRuns(unittest.TestCase):
    def test_preserves_slow_run_in_range_and_pair_ratios(self):
        result=compare([report(100,10),report(120,30)],[report(110,20),report(110,20)])
        wheel=result['events']['wheel']
        self.assertEqual(wheel['native']['p50_us_by_run'],[10,30])
        self.assertEqual(wheel['native']['p50_us_range'],[10,30])
        self.assertEqual(wheel['native_over_linux_p50_by_pair'],[.5,1.5])
        self.assertFalse(wheel['all_pairs_native_p50_not_greater'])
    def test_rejects_incomplete_rejected_or_mismatched_runs(self):
        for mutate in (lambda r:r['samples'].pop(),
                       lambda r:r['samples'][0].update(accepted=False),
                       lambda r:r['summary']['key'].update(p50_us=1),
                       lambda r:r.update(clock='guest'),
                       lambda r:r['samples'][0].update(kind='unknown')):
            bad=report(100,10);mutate(bad)
            with self.assertRaises(ValueError):compare([bad],[report(100,10)])
        with self.assertRaises(ValueError):compare([report(100,10)],[])

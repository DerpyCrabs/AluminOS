import copy
import unittest
from compare_idle import compare
from test_compare_runs import report
from trace_samples import summary


class ProspectiveIdleRule(unittest.TestCase):
    def test_exact_inclusive_boundary_and_worse_control(self):
        result=compare(report(10000,20000),report(14200,23000),report(12000,19000))
        self.assertTrue(result['passed'])
        self.assertEqual(result['events']['key']['p99_us']['limit_us'],14200)
        self.assertEqual(result['events']['wheel']['p50_us']['limit_us'],23000)
        self.assertFalse(compare(report(10000,20000),report(14201,23000),report(12000,19000))['passed'])
    def test_each_kind_and_both_percentiles_must_pass(self):
        baseline=report(10000,10000)
        for kind in ('key','wheel'):
            candidate=copy.deepcopy(baseline)
            selected=[sample for sample in candidate['samples'] if sample['kind']==kind]
            for sample in selected[-3:]:sample['latency_us']=12001
            candidate['summary']=summary(candidate['samples'])
            result=compare(baseline,candidate,baseline)
            self.assertTrue(result['events'][kind]['p50_us']['passed'])
            self.assertFalse(result['events'][kind]['p99_us']['passed']);self.assertFalse(result['passed'])
    def test_missing_rejected_duplicate_and_changed_endpoint_reject(self):
        for mutate in (lambda r:r['samples'].pop(),lambda r:r['samples'][0].update(accepted=False),
                lambda r:r['samples'][1].update(input_index=0),lambda r:r.update(endpoint='first glyph')):
            bad=report(10000,10000);mutate(bad)
            for position in range(3):
                rows=[report(10000,10000) for _ in range(3)];rows[position]=bad
                with self.subTest(position=position),self.assertRaises(ValueError):compare(*rows)


if __name__=='__main__':unittest.main()

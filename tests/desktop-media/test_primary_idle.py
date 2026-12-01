"""Executable negative controls for real probe reduction and timing acceptance."""
import unittest
from primary_idle_oracle import CLASSES, probe, compare


def serial(policy='deadline', late=100):
    text = ''
    for delay in CLASSES:
        text += f'AluminOS: PRIMARY-IDLE samples-ns={delay} values='+','.join([str(late)]*1000)+'\n'
    for delay in CLASSES:
        wfi = 1000 if delay and policy == 'deadline' else 0
        text += f'AluminOS: PRIMARY-IDLE class-ns={delay} count=1000 p99-ns={late} max-ns={late} wfi={wfi}\n'
    return text+'AluminOS: TEST PASS\n'


class NativeIdleControls(unittest.TestCase):
    def test_raw_nearest_rank_and_policy_are_required(self):
        result = probe(serial(), 'deadline')
        self.assertEqual(result['classes'][10_000_000]['p99_ns'], 100)
        for wrong in [serial()[:-1], serial().replace('count=1000', 'count=999', 1),
                      serial().replace('p99-ns=100', 'p99-ns=99', 1),
                      serial().replace('values=100,', 'values=', 1),
                      serial().replace('AluminOS: TEST PASS', 'AluminOS: TEST FAIL'),
                      serial()+serial(), serial('legacy')]:
            with self.assertRaises(ValueError):
                probe(wrong, 'deadline')

    def test_runtime_requires_event_only_and_before_release_completion(self):
        begin='AluminOS: PRIMARY-IDLE probe=begin\n'
        event='AluminOS: PRIMARY-IDLE event-only polls=8 wake=1 wfi=0\n'
        end='AluminOS: PRIMARY-IDLE completed before-ap-release=true\nAluminOS: SMP BEGIN cpus=4\n'
        raw=serial().removesuffix('AluminOS: TEST PASS\n')
        self.assertEqual(probe(begin+event+raw+end, 'deadline',runtime=True)['classes'][0]['count'],1000)
        for incomplete in (begin+raw+end,begin+event+raw,raw+end,begin+event+event+raw+end):
            with self.assertRaises(ValueError):
                probe(incomplete,'deadline',runtime=True)

    def test_predeclared_thresholds_do_not_accept_cpu_gain_as_timing(self):
        a = probe(serial('legacy'), 'legacy')
        good = probe(serial(late=1_000_000), 'deadline')
        self.assertTrue(compare(a, good, a)['timing_acceptance'])
        bad = probe(serial(late=1_000_001), 'deadline')
        self.assertFalse(compare(a, bad, a)['timing_acceptance'])
        slow_control = probe(serial('legacy', late=900_000), 'legacy')
        self.assertTrue(compare(a, bad, slow_control)['timing_acceptance'])
        maximum = probe(serial(late=20_000_001), 'deadline')
        self.assertFalse(compare(slow_control, maximum, slow_control)['timing_acceptance'])
        with self.assertRaises(ValueError):
            compare(good, a, a)


if __name__ == '__main__':
    unittest.main()

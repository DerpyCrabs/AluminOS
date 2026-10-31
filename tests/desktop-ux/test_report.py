"""Baseline reduction controls; execute on remote test hosts only."""
import copy
import unittest

import oracle
import report


class ReportTests(unittest.TestCase):
    def test_fatal_and_partial_cleanup_override_old_pass_without_changing_input(self):
        raw = {'stages': [{'stage': 'cleanup', 'status': 'passed',
                          'result': [{'view': 3, 'closed': False}]}]}
        original = copy.deepcopy(raw)
        derived = oracle.classify_run(raw, 'VERIFICATION FAILED: slot')
        self.assertEqual(derived['overall_verdict'], 'guest-failure')
        self.assertEqual(derived['stages'][0]['status'], 'blocked')
        self.assertEqual(raw, original)

    def test_blocked_and_incomplete_actions_never_become_success_latencies(self):
        base = {'action_id': 'a', 'name': 'open', 'phase': 'sent'}
        failed = dict(base, phase='finished', status='blocked', action_to_content_upper_ms=12)
        values = report.action_results([base, failed, dict(base, action_id='b')])
        self.assertEqual([row['status'] for row in values], ['blocked', 'incomplete'])
        self.assertTrue(all(row['content_upper_ms'] is None for row in values))
        with self.assertRaises(ValueError):
            report.action_results([failed, failed])

    def test_stage_cpu_excludes_samples_outside_that_stage(self):
        def sample(ns, ticks):
            return {'monotonic_ns': ns, 'process': {'start_ticks': 4, 'user_ticks': ticks,
                    'system_ticks': 0, 'rss_bytes': 1024}}
        values = report.stage_resources([{'stage': 'healthy', 'started_ns': 0,
                  'finished_ns': 2_000_000_000}],
                  [sample(0, 0), sample(2_000_000_000, 200), sample(20_000_000_000, 200)], 100)
        self.assertEqual(values[0]['qemu_cpu_percent'], 100)
        self.assertEqual(values[0]['samples'], 2)


if __name__ == '__main__':
    unittest.main()

import importlib.util
import json
from pathlib import Path
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]
spec = importlib.util.spec_from_file_location('report', ROOT/'xtask/report.py')
report = importlib.util.module_from_spec(spec)
spec.loader.exec_module(report)


class ReportTests(unittest.TestCase):
    def test_report_links_previous_run_and_identifies_changed_inputs(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            for index, files in enumerate([{'keep':'a', 'edit':'b', 'remove':'c'}, {'keep':'a', 'edit':'d', 'add':'e'}]):
                evidence = root/f'run.{index}'
                invocation = evidence/f'logs/run-{index}-1'
                invocation.mkdir(parents=True)
                (invocation/'requested-command.json').write_text('["run","--machine","spark-3"]')
                (invocation/'source-manifest.json').write_text(json.dumps({'files':files}))
                result = report.summarize(evidence, 'spark-3', '/remote', 0)
            result = report.summarize(evidence, 'spark-3', '/remote', 0)
            self.assertEqual(result['previous_summary'], str(root/'run.0/summary.json'))
            self.assertEqual(result['invocations'][0]['source_changes_since_previous_matching_command'],
                             {'added':['add'], 'removed':['remove'], 'changed':['edit']})

    def test_vfio_summary_is_not_an_extra_failed_guest(self):
        with tempfile.TemporaryDirectory() as directory:
            evidence = Path(directory)/'run.vfio'
            invocation = evidence/'logs/run-1-2'
            for cycle in ('cycle-1', 'cycle-2'):
                (invocation/cycle).mkdir(parents=True)
                (invocation/cycle/'outcome.json').write_text('{"success": true}')
            (invocation/'outcome.json').write_text('{"passed": true, "cycles": 2}')
            run, = report.summarize(evidence, 'mind', '/remote', 0)['invocations']
            self.assertTrue(run['aggregate_outcome']['passed'])
            self.assertEqual(len(run['guests']), 2)
            self.assertTrue(all(g['verification_complete'] for g in run['guests']))

    def test_flat_vm_with_missing_failed_and_successful_validation(self):
        with tempfile.TemporaryDirectory() as directory:
            evidence = Path(directory)/'run.flat'
            vm = evidence/'logs/run-1-2'
            vm.mkdir(parents=True)
            (vm/'qmp.jsonl').write_text('')
            for success in (None, False, True):
                if success is not None:
                    (vm/'outcome.json').write_text(json.dumps(dict(success=success)))
                report.summarize(evidence, 'mind', '/remote', 0)
                data = json.loads((evidence/'summary.json').read_text())
                guest, = data['invocations'][0]['guests']
                self.assertEqual(guest['remote_directory'], '/remote/target/xtask/logs/run-1-2')
                self.assertEqual(guest['verification_complete'], success is True)

    def test_late_validator_failure_overrides_intermediate_guest_pass(self):
        with tempfile.TemporaryDirectory() as directory:
            evidence = Path(directory)/'run.owned'
            guest = evidence/'logs/run-1-2/aarch64-pass-3-2'
            guest.mkdir(parents=True)
            (evidence/'session.log').write_text('xtask: command failed: test-timer.py\n')
            (guest/'validation.json').write_text('{}')
            (guest/'result.txt').write_text('result=Ok(Pass)\n')
            (guest/'serial.log').write_text('AluminOS: TEST PASS\n')
            (guest/'outcome.json').write_text(json.dumps({'success':False,'error':'timer evidence missing'}))
            (guest/'qmp.jsonl').write_text('null\n[]\n1\n{malformed\n{"event":"SHUTDOWN"}\n')
            result = report.summarize(evidence, 'spark-3', '/remote', 1)
            self.assertFalse(result['command_succeeded'])
            actual = result['invocations'][0]['guests'][0]
            self.assertFalse(actual['verification_complete'])
            self.assertIn('timer', actual['outcome']['error'])
            self.assertEqual(actual['qmp_tail_events'][0]['event'], 'SHUTDOWN')
            self.assertTrue(result['error_lines'])
            self.assertIn('timer evidence missing', (evidence/'summary.md').read_text())
            self.assertIn('validation.json', (evidence/'summary.md').read_text())
            self.assertEqual(json.loads((evidence.parent/'latest.json').read_text())['summary'], str(evidence/'summary.json'))

    def test_expected_failure_success_is_distinct_from_unverified_diagnostic(self):
        with tempfile.TemporaryDirectory() as directory:
            evidence = Path(directory)/'run.owned'
            guest = evidence/'logs/run-1-2/aarch64-fail-3-2'
            guest.mkdir(parents=True)
            (guest/'outcome.json').write_text(json.dumps({'success':True,'expected':'Fail'}))
            (guest/'diagnostic-outcome.txt').write_text('unverified: needs visual review')
            result = report.summarize(evidence, 'spark-3', '/remote', 0)
            actual = result['invocations'][0]['guests'][0]
            self.assertTrue(actual['verification_complete'])
            self.assertIn('unverified', actual['acceptance_note'])
            (guest/'outcome.json').write_text('{truncated')
            result = report.summarize(evidence, 'spark-3', '/remote', 1)
            self.assertFalse(result['invocations'][0]['guests'][0]['verification_complete'])

    def test_build_failure_without_guest_and_bounded_log_tail(self):
        with tempfile.TemporaryDirectory() as directory:
            evidence = Path(directory)/'run.owned'
            evidence.mkdir()
            (evidence/'session.log').write_text('old output\n'*20000 + 'error[E0001]: build failed\n')
            result = report.summarize(evidence, 'spark-3', '/remote', 101)
            self.assertEqual(result['invocations'], [])
            self.assertTrue(result['session_tail']['truncated'])
            self.assertEqual(result['error_lines'], ['error[E0001]: build failed'])
            self.assertLess(len(result['session_tail']['text']), 65537)


if __name__ == '__main__': unittest.main()

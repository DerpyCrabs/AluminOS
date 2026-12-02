import tempfile
import unittest
from pathlib import Path

from report import extract_fault_pcs, summarize


class ReportTests(unittest.TestCase):
    def report(self, log, exit_code):
        with tempfile.TemporaryDirectory() as tmp:
            evidence = Path(tmp) / 'run'
            evidence.mkdir()
            (evidence / 'session.log').write_text(log)
            summary = summarize(evidence, 'mind', '/remote', exit_code)
            return summary, (evidence / 'summary.md').read_text()

    def test_passing_negative_tests(self):
        summary, markdown = self.report('AssertionError\nValueError\n', 0)
        self.assertEqual(summary['error_lines'], [])
        self.assertNotIn('## Error context', markdown)

    def test_disconnect_context(self):
        lines = [f'step {i}' for i in range(25)]
        summary, markdown = self.report('\n\n'.join(lines), 255)
        self.assertEqual(summary['error_lines'], lines[-20:])
        self.assertIn('## Error context', markdown)

    def test_fault_pcs(self):
        text = ('rip=0xffffffff80123456 pc=0xffff800000100020\n'
                'backtrace= 0xffffffff80100000 0xffffffff80100040 0xffffffff80123456')
        self.assertEqual(extract_fault_pcs(text), [
            '0xffffffff80123456', '0xffff800000100020', '0xffffffff80100000', '0xffffffff80100040'])


if __name__ == '__main__':
    unittest.main()

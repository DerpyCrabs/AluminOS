import json
import os
from pathlib import Path
import subprocess
import shutil
import tempfile
import unittest


class RunnerSpans(unittest.TestCase):
    def test_stages_and_early_failure(self):
        # Extract the real functions, avoiding any remote.sh entrypoint or VM.
        source = Path(__file__).with_name('remote.sh').read_text()
        functions = source[source.index('    span_now()'):source.index('    # EXIT runs')]
        helper = Path(__file__).with_name('runner-spans.py').resolve()
        for failure in (False, True):
            with self.subTest(failure=failure), tempfile.TemporaryDirectory() as directory:
                script = 'set -eu\nspan_clock=$1\nevidence=$2\n' + functions + """
span_run local_lock_wait bash -c 'sleep 0.05'
span_run source_rsync bash -c 'exit "$1"' mock "$3" || exit $?
span_run report_generation true
"""
                run = subprocess.run(['bash', '-c', script, 'fixture', str(helper), directory, '23' if failure else '0'])
                self.assertEqual(run.returncode, 23 if failure else 0)
                rows = [json.loads(line) for line in (Path(directory)/'spans.jsonl').read_text().splitlines()]
                self.assertGreaterEqual(rows[0]['duration_ns'], 50_000_000)
                self.assertEqual(rows[1]['result'], 23 if failure else 0)
                self.assertEqual(len(rows), 2 if failure else 3)
                for row in rows:
                    self.assertEqual(set(row), {'stage', 'duration_ns', 'result'})

    def test_sync_installs_changed_inputs_with_fresh_mtime(self):
        source = Path(__file__).with_name('remote.sh').read_text()
        line = next(line for line in source.splitlines() if 'span_run source_rsync rsync' in line)
        options = line.split('source_rsync rsync ', 1)[1].split(' "$root/"', 1)[0].split()
        with tempfile.TemporaryDirectory() as directory:
            inputs, checkout = (Path(directory) / name for name in ('inputs', 'checkout'))
            inputs.mkdir()
            checkout.mkdir()
            for parent, value in ((inputs, 'new'), (checkout, 'old')):
                for name, content in (('changed', value), ('unchanged', 'same')):
                    path = parent / name
                    path.write_text(content)
                    os.utime(path, (100, 100))
            subprocess.run(['rsync', *options, str(inputs) + '/', str(checkout)], check=True, capture_output=True)
            self.assertEqual((checkout / 'changed').read_text(), 'new')
            self.assertGreater((checkout / 'changed').stat().st_mtime, 100)
            self.assertEqual((checkout / 'unchanged').stat().st_mtime, 100)

    def test_real_runner_retains_early_sync_failure(self):
        source=Path(__file__).with_name('remote.sh').read_text()
        body=source[source.index('run_one() ('):source.index('\nstatus=0\nif [[ "$target" == all ]]')]
        with tempfile.TemporaryDirectory() as directory:
            root=Path(directory);(root/'scripts').mkdir()
            shutil.copyfile(Path(__file__).with_name('runner-spans.py'),root/'scripts/runner-spans.py')
            script='set -euo pipefail\nroot=$1; action=run; cpu_profile=false; runner_override=\n'
            script+='ssh() { printf "/home/crab/Projects/AluminOS-build\\n"; }\nrsync() { return 23; }\n'
            script+=body+'\nrun_one x86_64\n'
            history = root/'target/remote-evidence/mind'
            history.mkdir(parents=True)
            for index in range(21):
                old = history/f'run.{index:08d}'
                old.mkdir()
                os.utime(old, (index + 1, index + 1))
            run=subprocess.run(['bash','-c',script,'fixture',directory],capture_output=True,text=True)
            self.assertEqual(run.returncode,23,run.stderr)
            evidence=list((root/'target/remote-evidence/mind').glob('run.*'))
            self.assertEqual(len(evidence),20)
            self.assertFalse((history/'run.00000000').exists())
            self.assertFalse((history/'run.00000001').exists())
            self.assertTrue((history/'run.00000019').is_dir())
            self.assertTrue((history/'run.00000020').is_dir())
            evidence = [path for path in evidence if (path/'exit-status').is_file()]
            self.assertEqual((evidence[0]/'exit-status').read_text().strip(),'23')
            rows=[json.loads(x) for x in (evidence[0]/'spans.jsonl').read_text().splitlines()]
            self.assertEqual([r['stage'] for r in rows],['local_lock_wait','ssh_discovery','source_rsync'])
            self.assertEqual(rows[-1]['result'],23)


if __name__ == '__main__':
    unittest.main()

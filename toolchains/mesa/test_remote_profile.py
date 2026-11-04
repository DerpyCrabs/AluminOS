import os
from pathlib import Path
import subprocess
import unittest


class RemoteCompilerProfile(unittest.TestCase):
    def test_spark_cpu_exception_never_admits_gpu_or_implicit_execution(self):
        script = Path(__file__).resolve().parents[2] / 'scripts/remote.sh'
        for case, mode, action, runner in [
            ('nvidia', '1', 'run', 'spark-2'), ('browser-nvidia', '1', 'run', 'spark-2'),
            ('mesa-nvidia', '1', 'run', 'spark-2'), ('', '0', 'run', 'spark-2'),
            ('cxx', 'prepared', 'run', 'spark-2'),
            ('cxx', '1', 'test', 'spark-2'), ('cxx', '1', 'run', 'spark-1')]:
            command = ['bash', str(script), action, '--target', 'x86_64', '--runner', runner]
            if case:
                command += ['--case', case]
            result = subprocess.run(command,
                                    env=dict(os.environ, ALUMINOS_MESA_BUILD=mode),
                                    capture_output=True, timeout=5)
            self.assertEqual(result.returncode, 2, result.stderr)
            self.assertNotIn(b'Runner:', result.stdout)


if __name__ == '__main__':
    unittest.main()

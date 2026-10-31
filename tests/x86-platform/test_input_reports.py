import os,subprocess,tempfile,unittest
from pathlib import Path
ROOT=Path(__file__).resolve().parents[2]
class Reports(unittest.TestCase):
    def test_real_emulator_report_policy_preserves_edges_under_backpressure(self):
        (ROOT/'target').mkdir(exist_ok=True)
        with tempfile.TemporaryDirectory(dir=ROOT/'target',prefix='input-report-control-') as directory:
            binary=Path(directory)/'reports'
            subprocess.run([os.environ.get('CC','cc'),'-std=c11','-O2','-Wall','-Wextra','-Werror',
                '-I',str(ROOT/'board/qemu-q35/input-qemu'),str(Path(__file__).with_name('fixtures')/'input-reports.c'),'-o',str(binary)],check=True)
            result=subprocess.run([str(binary)],check=True,capture_output=True,text=True)
            self.assertIn('PASS bounded pending motion',result.stdout)
if __name__=='__main__':unittest.main()

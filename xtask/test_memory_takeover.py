import importlib.util
from pathlib import Path
import tempfile
import unittest

spec = importlib.util.spec_from_file_location('takeover', Path(__file__).resolve().parents[1]/'scripts/test-memory-takeover.py')
takeover = importlib.util.module_from_spec(spec)
spec.loader.exec_module(takeover)

class MemoryTakeover(unittest.TestCase):
    def test_native_cxx_budget_does_not_weaken_other_profiles(self):
        def text(tables):
            return (f'AluminOS: OWNED-MEMORY roots=1 tables={tables} leaves=300000 page-size=4096\n'
                    'AluminOS: ACPI reread checksum=ok\nAluminOS: TEST PASS\n')
        takeover.verify('x86_64', text(700), native_cxx=True)
        with self.assertRaises(AssertionError): takeover.verify('x86_64', text(700))
        with self.assertRaises(AssertionError): takeover.verify('x86_64', text(1025), native_cxx=True)
        with self.assertRaises(AssertionError): takeover.verify('aarch64', text(700), native_cxx=True)
        with self.assertRaises(AssertionError): takeover.verify('x86_64', text(700), browser=True, native_cxx=True)
    def check_log(self, tables, smp=False, cpus=4):
        text = (f'AluminOS: OWNED-MEMORY roots=1 tables={tables} leaves=2097152 page-size=4096\n'
                'AluminOS: ACPI reread checksum=ok\n'
                f'AluminOS: SMP-HOST STARTED cpus={cpus} primary-runtime=retained\n'
                'AluminOS: BROWSER entry-result=0 startup=ready\n')
        with tempfile.TemporaryDirectory() as directory:
            path=Path(directory)/'serial.log'; path.write_text(text)
            takeover.check('x86_64',path,True,smp)

    def test_large_budget_requires_explicit_four_cpu_browser(self):
        with self.assertRaises(AssertionError): self.check_log(4400)
        with self.assertRaises(AssertionError): self.check_log(4400,True,1)
        self.check_log(4400,True)
        with self.assertRaises(AssertionError): self.check_log(8193,True)
        self.check_log(200)

if __name__=='__main__': unittest.main()

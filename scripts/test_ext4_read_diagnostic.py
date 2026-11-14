import importlib.util
from pathlib import Path
import tempfile
import unittest
spec=importlib.util.spec_from_file_location('diagnostic',Path(__file__).with_name('ext4_read_diagnostic.py'))
diagnostic=importlib.util.module_from_spec(spec);spec.loader.exec_module(diagnostic)
class Tests(unittest.TestCase):
    def test_request_is_runtime_module_and_duplicate_is_rejected(self):
        with tempfile.TemporaryDirectory() as directory:
            esp=Path(directory);(esp/'limine.conf').write_text('kernel_path: boot():/kernel\n')
            diagnostic.stage_request(esp)
            self.assertEqual((esp/'ext4-read-diagnostic').read_bytes(),b'pattern-v1\n')
            self.assertIn('aluminos-ext4-read-diagnostic-v1',(esp/'limine.conf').read_text())
            with self.assertRaises(ValueError):diagnostic.stage_request(esp)
    def test_fixture_is_deterministic_and_matches_guest_contract(self):
        data=diagnostic.payload();self.assertEqual(len(data),131101)
        for i in (0,1,250,251,8190,65536,131100):self.assertEqual(data[i],(i*37+11)%251)
    def test_failed_or_incomplete_runtime_never_validates(self):
        for line in ('','ext4-smp-read result=FAIL','AluminOS: browser-native ext4-smp-read result=PASS clients=2 homes=0x6 joined=1'):
            with self.assertRaises(ValueError):diagnostic.validate(line)
        diagnostic.validate('AluminOS: browser-native ext4-smp-read result=PASS clients=2 homes=0x6 joined=2')
        good='AluminOS: browser-native ext4-smp-read result=PASS clients=2 homes=0x6 joined=2'
        for bad in (good+'\n'+good,good+'0',good.replace('0x6','0x2'),good.replace('PASS','FAIL')):
            with self.assertRaises(ValueError):diagnostic.validate(bad)
if __name__=='__main__':unittest.main()

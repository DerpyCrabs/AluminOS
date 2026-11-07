"""Aggregated validation preserves selection, failure collection and single reads."""
import importlib.util
import json
from pathlib import Path
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[2]
spec = importlib.util.spec_from_file_location('verify_guest', ROOT/'xtask/verify_guest.py')
module = importlib.util.module_from_spec(spec)
spec.loader.exec_module(module)

class Validators(unittest.TestCase):
    def test_selection_and_single_read(self):
        cases = {
            'pass': ['boot-state','memory-takeover','filesystem','component','frames','timer','runtime','acpi-runtime'],
            'fail': ['boot-state','memory-takeover','filesystem','component','frames','timer'],
            'component-fatal': ['boot-state','memory-takeover','filesystem','component'],
            'memory-post': ['boot-state','memory-takeover'],
            'threads': ['boot-state','memory-takeover','filesystem','component','frames','timer','runtime','acpi-runtime','threads'],
        }
        with tempfile.TemporaryDirectory() as directory:
            serial = Path(directory)/'serial.log'
            for case, names in cases.items():
                called = []
                def load(name):
                    return SimpleNamespace(verify=lambda *args, **kwargs: called.append((name,args,kwargs)))
                with patch.object(module, 'load', side_effect=load), patch.object(Path, 'read_text', return_value='transcript') as read:
                    rows = module.verify('aarch64',case,serial)
                    read.assert_called_once()
                self.assertEqual([r['check'] for r in rows],names)
                self.assertEqual([r[0] for r in called],names)
                self.assertEqual(called[0][1],('aarch64','transcript',False))
                if case == 'component-fatal': self.assertEqual(called[-1][1],('transcript',True))

    def test_real_invalid_transcript_reports_every_failure(self):
        with tempfile.TemporaryDirectory() as directory:
            serial = Path(directory)/'serial.log'
            serial.write_text('AluminOS: TEST PASS\n')
            with self.assertRaises(ValueError): module.verify('aarch64','pass',serial)
            rows = json.loads((serial.parent/'validation.json').read_text())['checks']
            self.assertEqual(len(rows),8)
            self.assertTrue(all(not row['success'] and row['error'] for row in rows))

    def test_browser_flags_and_no_takeover(self):
        with tempfile.TemporaryDirectory() as directory:
            serial=Path(directory)/'serial.log';serial.write_text('browser')
            called=[]
            with patch.object(module,'load',return_value=SimpleNamespace(verify=lambda *args, **kwargs:called.append((args,kwargs)))):
                rows=module.verify('x86_64','browser',serial,browser=True,smp_browser=True)
                self.assertEqual(called,[(('x86_64','browser',True),{}),(('x86_64','browser',True,True),{'native_cxx':False,'large_browser':False})])
                called.clear()
                module.verify('x86_64','browser-ext4',serial,browser=True)
                self.assertEqual(called[-1],(('x86_64','browser',True,False),{'native_cxx':False,'large_browser':True}))
                called.clear()
                module.verify('x86_64','cxx-ext4',serial)
                self.assertEqual(called[-1],(('x86_64','browser',False,False),{'native_cxx':True,'large_browser':False}))
                rows=module.verify('x86_64','browser',serial,browser=True,takeover=False)
                self.assertEqual(len(rows),1)

if __name__ == '__main__':unittest.main()

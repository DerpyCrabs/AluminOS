#!/usr/bin/env python3
import importlib.util
from pathlib import Path
import tempfile
import unittest
import subprocess
from unittest.mock import patch

spec = importlib.util.spec_from_file_location('rebuild_engine', Path(__file__).with_name('rebuild-engine.py'))
module = importlib.util.module_from_spec(spec)
spec.loader.exec_module(module)


class Rebuild(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)

    def test_publication_output_requires_one_valid_manifest(self):
        invocation=self.root/'invocation';invocation.mkdir()
        record=b'{"manifest":"/system/manifest.json","sha256":"'+b'a'*64+b'"}\n'
        result=subprocess.CompletedProcess([],0,stdout=record,stderr=b'')
        with patch.object(module.subprocess,'run',return_value=result):
            package=module.complete_desktop(self.root,invocation,'/browser/manifest.json@'+'b'*64)
        self.assertEqual(package['manifest'],'/system/manifest.json')
        for output in (b'',record+record,b'{"manifest":"relative","sha256":"bad"}\n'):
            with patch.object(module.subprocess,'run',return_value=subprocess.CompletedProcess([],0,stdout=output,stderr=b'')):
                with self.assertRaises(ValueError):module.complete_desktop(self.root,invocation,'input')


if __name__ == '__main__': unittest.main()

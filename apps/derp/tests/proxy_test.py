"""Host fixture tests; run on assigned ARM host, never an app service protocol."""
import importlib.util
from pathlib import Path
import unittest
spec=importlib.util.spec_from_file_location('fixture',Path(__file__).resolve().parents[3]/'xtask/https_fixture.py')
fixture=importlib.util.module_from_spec(spec)
spec.loader.exec_module(fixture)
class OriginTests(unittest.TestCase):
    def test_dedicated_host_backend_only(self):
        self.assertEqual(fixture.derp_origin('http://127.0.0.1:31983'),31983)
        for origin in ['https://127.0.0.1:31983','http://example.com:31983','http://127.0.0.1:0','http://127.0.0.1:31983/other','http://user@127.0.0.1:31983','http://127.0.0.1:31983?x=1']:
            with self.assertRaises(ValueError,msg=origin): fixture.derp_origin(origin)
if __name__=='__main__': unittest.main()

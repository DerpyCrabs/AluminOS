import os
from pathlib import Path
import subprocess
import tempfile
import unittest
ROOT = Path(__file__).resolve().parents[2]
class CacheBudget(unittest.TestCase):
    def test_eviction_bounds_bytes_variants_and_pending_metadata(self):
        parent=ROOT/'target/http-cache-tests';parent.mkdir(parents=True,exist_ok=True)
        output=Path(tempfile.mkdtemp(dir=parent))/'budget'
        subprocess.run([os.environ.get('CXX','c++'),'-std=c++20','-Wall','-Wextra','-Werror',
            '-I'+str(ROOT/'personality/browser-shell'),str(ROOT/'tests/desktop-ux/fixtures/cache/budget.cpp'),'-o',str(output)],check=True)
        subprocess.run([str(output)],check=True)
if __name__=='__main__':unittest.main()

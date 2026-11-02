"""Execute the production x86 timer programming transaction with immediate expiry."""
from pathlib import Path
import os
import subprocess
import tempfile
import unittest
ROOT=Path(__file__).resolve().parents[2]

class Deadline(unittest.TestCase):
    def test_expired_compare_is_delivered_and_failures_disarm(self):
        source=(ROOT/'arch/x86_64/runtime.rs').read_text()
        start=source.index('        pub fn arm_timer(')
        body=source.index('{',start);end=body+1;depth=1
        while depth:
            depth+=(source[end]=='{')-(source[end]=='}');end+=1
        parent=ROOT/'target/deadline-tests';parent.mkdir(parents=True,exist_ok=True)
        run=Path(tempfile.mkdtemp(dir=parent))
        (run/'method.rs').write_text('impl Runtime {\n'+source[start:end]+'\n}')
        (run/'driver.rs').write_bytes((ROOT/'tests/desktop-ux/fixtures/deadline/driver.rs').read_bytes())
        with (run/'build.log').open('w') as log:
            subprocess.run([os.environ.get('RUSTC','rustc'),'--edition=2024',str(run/'driver.rs'),'-o',str(run/'test')],stdout=log,stderr=subprocess.STDOUT,check=True)
        subprocess.run([str(run/'test')],check=True)

if __name__=='__main__':unittest.main()

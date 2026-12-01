"""Execute native owner command handlers with two independently selected owners."""
from pathlib import Path
import subprocess
import tempfile
import unittest

ROOT=Path(__file__).resolve().parents[2]

def method(source,name):
    start=source.index('    pub(crate) fn '+name+'(')
    end=source.index('{',start)+1;depth=1
    while depth:
        depth+=(source[end]=='{')-(source[end]=='}');end+=1
    return source[start:end]

class Diagnostics(unittest.TestCase):
    def test_broadcast_commands_ignore_unselected_owner_and_preserve_selected_failures(self):
        source=(ROOT/'kernel/src/usb_device.rs').read_text()
        methods='\n'.join(method(source,n) for n in ('storage_timeout_probe','storage_reconnect','storage_write_watch','storage_watch','storage_consumer_finished'))
        fixture=(Path(__file__).with_name('fixtures')/'usb_diagnostics.rs').read_text().replace('// NATIVE_METHODS',methods)
        parent=ROOT/'target/usb-diagnostic-tests';parent.mkdir(parents=True,exist_ok=True)
        with tempfile.TemporaryDirectory(dir=parent) as tmp:
            path=Path(tmp);(path/'test.rs').write_text(fixture)
            subprocess.run(['rustc','--edition=2024','--test',str(path/'test.rs'),'-o',str(path/'test')],check=True)
            subprocess.run([str(path/'test')],check=True,timeout=15)

if __name__=='__main__':unittest.main()

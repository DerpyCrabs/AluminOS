"""Exercise the production rsync filter without a VM or network."""
import subprocess
import tempfile
import unittest
from pathlib import Path


class EvidenceFilter(unittest.TestCase):
    def test_collects_results_without_boot_inputs(self):
        with tempfile.TemporaryDirectory() as temporary:
            root=Path(temporary);source=root/'source';dest=root/'dest'
            keep=['result.json','cycle-1/serial.log','cycle-1/qmp.jsonl',
                  'cycle-1/game.png','cycle-1/qemu-block.trace','timings.json']
            omit=['cycle-1/esp/kernel','cycle-1/esp/input.json',
                  'cycle-1/roms/table.json','cycle-1/roms/firmware.fd',
                  'library.payload','cycle-1/root.raw','build/manifest.json']
            for name in keep+omit:
                path=source/name;path.parent.mkdir(parents=True,exist_ok=True);path.write_text(name)
            subprocess.run(['rsync','-am','--filter=merge '+str(Path(__file__).with_name('evidence.filter')),
                            str(source)+'/',str(dest)+'/'],check=True)
            self.assertEqual(sorted(str(p.relative_to(dest)) for p in dest.rglob('*') if p.is_file()),sorted(keep))


if __name__=='__main__':unittest.main()

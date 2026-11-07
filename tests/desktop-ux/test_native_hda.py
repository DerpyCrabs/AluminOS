import os
from pathlib import Path
import subprocess
import tempfile
import unittest


class NativeAudioOwner(unittest.TestCase):
    def test_application_admission_pcm_and_retirement(self):
        root=Path(__file__).resolve().parents[2]
        parent=root/'target/native-hda-tests';parent.mkdir(parents=True,exist_ok=True)
        with tempfile.TemporaryDirectory(dir=parent) as directory:
            out=Path(directory)
            source=Path(__file__).with_name('fixtures')/'native_hda.rs'
            (out/'test.rs').write_text(source.read_text().replace('@ROOT@',str(root)))
            subprocess.run([os.environ.get('RUSTC','rustc'),'--edition=2024','--test',str(out/'test.rs'),'-o',str(out/'test')],check=True)
            subprocess.run([str(out/'test')],check=True,timeout=10)


if __name__=='__main__':unittest.main()

"""Compile and exercise the actual added pipeline-cache helpers on the runner."""
from pathlib import Path
import subprocess
import tempfile
import unittest


class PipelineCache(unittest.TestCase):
    def test_persistence_identity_failures_and_shutdown(self):
        here=Path(__file__).resolve().parent
        patch=(here/'pipeline-cache.patch').read_text()
        first=patch.split('@@',2)[2].split('@@',1)[0]
        helpers='\n'.join(line[1:] for line in first.splitlines() if line.startswith('+'))
        template=(here/'fixtures/pipeline-cache.c').read_text()
        with tempfile.TemporaryDirectory() as temporary:
            root=Path(temporary);source=root/'cache.c';binary=root/'cache'
            source.write_text(template.replace('/* CACHE_HELPERS */',helpers))
            subprocess.run(['cc','-std=c11','-D_GNU_SOURCE','-fsanitize=undefined',
                            str(source),'-o',str(binary)],check=True)
            subprocess.run([str(binary),str(root/'cache-dir')],check=True)


if __name__=='__main__':unittest.main()

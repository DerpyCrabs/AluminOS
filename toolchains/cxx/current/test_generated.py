import concurrent.futures
import importlib.util
from pathlib import Path
import tempfile
import unittest

spec = importlib.util.spec_from_file_location('rust_build', Path(__file__).with_name('build-rust.py'))
m = importlib.util.module_from_spec(spec); spec.loader.exec_module(m)


class GeneratedInputs(unittest.TestCase):
    def test_parallel_builds_keep_running_wrapper_inode(self):
        with tempfile.TemporaryDirectory() as directory:
            p = Path(directory)/'rustc'
            m.write_generated(p, '#!/bin/sh\nexec compiler "$@"\n', 0o755)
            before = p.stat()
            with concurrent.futures.ThreadPoolExecutor(max_workers=8) as pool:
                list(pool.map(lambda _:m.write_generated(p,'#!/bin/sh\nexec compiler "$@"\n',0o755),range(64)))
            self.assertEqual((before.st_ino,before.st_mtime_ns),(p.stat().st_ino,p.stat().st_mtime_ns))
            self.assertEqual(p.stat().st_mode & 0o777,0o755)

    def test_new_target_does_not_truncate_inflight_reader(self):
        with tempfile.TemporaryDirectory() as directory:
            p = Path(directory)/'target.json'
            m.write_generated(p,'old target')
            with p.open() as old:
                m.write_generated(p,'new target')
                self.assertEqual(old.read(),'old target')
            self.assertEqual(p.read_text(),'new target')


if __name__ == '__main__':unittest.main()

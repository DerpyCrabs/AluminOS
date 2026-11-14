"""Link independent kernel hooks beside a multi-member native runtime archive."""
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

from native_rust_boundary import derive

PANIC = '_RNvCsaS0kMgGQ6Nj_7___rustc17rust_begin_unwind'
OOM = '_RNvCsaS0kMgGQ6Nj_7___rustc26___rust_alloc_error_handler'


class NativeRustBoundary(unittest.TestCase):
    def test_separate_hooks_cross_member_calls_and_cached_archive(self):
        configured = os.environ.get('ALUMINOS_LLVM')
        llvm = Path(configured) if configured else Path(shutil.which('llvm-nm')).parent
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            def compile(name, text):
                source = root/(name+'.c')
                source.write_text(text)
                obj = root/(name+'.o')
                subprocess.run(['cc', '-c', str(source), '-o', str(obj)], check=True)
                return obj
            hooks = compile('hooks', f'int panic(void) __asm__("{PANIC}");\n'
                f'int oom(void) __asm__("{OOM}");\n'
                'int panic(void){return 17;} int oom(void){return 26;}\n')
            caller = compile('caller', f'int panic(void) __asm__("{PANIC}");\n'
                f'int oom(void) __asm__("{OOM}");\n'
                'int native_entry(void){return panic()+oom();}\n')
            archive = root/'runtime.a'
            subprocess.run([llvm/'llvm-ar', 'rcs', archive, hooks, caller], check=True)
            original = archive.read_bytes()
            derived, proof = derive(archive, root/'derived', llvm)
            main = compile('kernel', f'int panic(void) __asm__("{PANIC}");\n'
                f'int oom(void) __asm__("{OOM}");\n'
                'int panic(void){return 100;} int oom(void){return 200;}\n'
                'int native_entry(void); int main(void){return native_entry()!=43 || panic()!=100 || oom()!=200;}\n')
            binary = root/'linked'
            subprocess.run(['cc', main, derived, '-o', binary], check=True)
            subprocess.run([binary], check=True)
            stamp = derived.stat().st_mtime_ns
            derive(archive, root/'derived', llvm)
            self.assertEqual(stamp, derived.stat().st_mtime_ns)
            self.assertEqual(original, archive.read_bytes())
            # Corrupt output cannot satisfy the identity cache.
            derived.write_bytes(b'corrupt')
            derive(archive, root/'derived', llvm)
            subprocess.run(['cc', main, derived, '-o', binary], check=True)
            subprocess.run([binary], check=True)
            self.assertTrue(proof.is_file())


if __name__ == '__main__':
    unittest.main()

import os
from pathlib import Path
import subprocess
import tempfile
import unittest


class NativeCargoSources(unittest.TestCase):
    def test_rust_only_archive_is_not_a_native_compiler_bundle(self):
        from build_target import verify_native_bundle
        with self.assertRaises(ValueError):
            verify_native_bundle(['lib.rmeta', 'lib.rmeta-link', 'compiler.rcgu.o'])
        verify_native_bundle(['libnir.a.p/nir.c.o', 'libmesa_util.a.p/os_time.c.o', 'nak_nir.o', 'bindings.o'])

    def test_prepared_modules_share_crate_root_and_fail_if_unprepared(self):
        here = Path(__file__).resolve().parent
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            builder = root / 'builder'
            subprocess.run(['rustc', '--edition=2021', str(here / 'native/build.rs'),
                            '-o', str(builder)], check=True)
            manifest = root / 'manifest'
            manifest.mkdir()
            (manifest / 'source.txt').write_text('prepared\n')
            output = root / 'out'
            output.mkdir()
            work = root / 'work'
            source = work / 'prepared'
            source.mkdir(parents=True)
            (source / 'lib.rs').write_text('#![no_std]\nmod child;\npub const VALUE: u32 = 42;\n'
                                          'pub fn result() -> u32 { child::value() }\n')
            (source / 'child').mkdir()
            (source / 'child/mod.rs').write_text('pub fn value() -> u32 { crate::VALUE }\n')
            env = dict(os.environ, CARGO_MANIFEST_DIR=str(manifest), OUT_DIR=str(output),
                       ALUMINOS_MESA_WORK=str(work), CARGO_CFG_TARGET_ARCH="aarch64")
            (output / 'obsolete').mkdir()
            (output / 'obsolete/mod.rs').write_text('compile_error!("stale tree");')
            (output / 'stale.rs').write_text('compile_error!("stale");')
            prepared = subprocess.run([str(builder)], env=env, check=True, capture_output=True, text=True)
            self.assertIn('cargo:rerun-if-changed=' + str(manifest / '../build.rs'), prepared.stdout)
            self.assertFalse((output / 'stale.rs').exists())
            self.assertFalse((output / 'obsolete').exists())
            crate = root / 'main.rs'
            crate.write_text('include!(concat!(env!("OUT_DIR"), "/lib.rs"));\n'
                             'fn main() { assert_eq!(result(), 42); }\n')
            binary = root / 'probe'
            subprocess.run(['rustc', '--edition=2021', str(crate), '-o', str(binary)],
                           env=env, check=True)
            subprocess.run([str(binary)], check=True)
            env['CARGO_PKG_NAME'] = 'aluminos-mesa-native-nak'
            result = subprocess.run([str(builder)], env=env, capture_output=True, text=True)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn('missing native compiler archive', result.stderr)
            env.pop('ALUMINOS_MESA_WORK')
            result = subprocess.run([str(builder)], env=env, capture_output=True, text=True)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn('prepare the pinned native Mesa sources', result.stderr)


if __name__ == '__main__':
    unittest.main()

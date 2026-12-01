"""Run on Mind/Spark: python3 -m unittest discover -s tests/build-pipeline -p test_composition.py."""
from pathlib import Path
import subprocess
import tempfile
import tomllib
import unittest

ROOT = Path(__file__).resolve().parents[2]

class CompositionTests(unittest.TestCase):
    def test_normal_machine_build_has_no_feature_selector(self):
        manifest = tomllib.loads((ROOT/'kernel/Cargo.toml').read_text())
        self.assertNotIn('features', manifest)
        source = (ROOT/'xtask/src/main.rs').read_text()
        image_builder = source.split('fn system_build_env(', 1)[1].split('fn run_qemu', 1)[0].split('checked(&mut cmd)?;', 1)[0]
        self.assertNotIn('"--features"', image_builder)
        self.assertTrue(all(not dep.get('optional', False) for dep in manifest['dependencies'].values() if isinstance(dep,dict)))

    def test_audio_and_profile_storage_are_system_services(self):
        manifest = tomllib.loads((ROOT / 'kernel/Cargo.toml').read_text())
        self.assertNotIn('native-hda', manifest.get('features', {}))
        self.assertNotIn('native-browser-storage', manifest.get('features', {}))
        self.assertFalse(manifest['dependencies']['aluminos-scheduler'].get('optional', False))
        hda = (ROOT / 'kernel/src/hda_device.rs').read_text()
        self.assertNotIn('VerifiedNvidiaDma', hda)
        self.assertNotIn('feature="test-nvidia"', hda)

    def test_real_guard_accepts_and_rejects_compositions(self):
        artifacts = ROOT/'target/composition-tests'
        artifacts.mkdir(parents=True, exist_ok=True)
        with tempfile.TemporaryDirectory(dir=artifacts) as directory:
            binary = Path(directory)/'composition-tests'
            subprocess.run(['rustc', '--edition=2024', '--test', str(ROOT/'kernel/machine_composition.rs'), '-o', str(binary)], check=True)
            subprocess.run([str(binary)], check=True)

    def test_window_service_registration_and_unavailable_device(self):
        artifacts = ROOT/'target/composition-tests'
        artifacts.mkdir(parents=True, exist_ok=True)
        with tempfile.TemporaryDirectory(dir=artifacts) as directory:
            binary = Path(directory)/'native-window-tests'
            subprocess.run(['rustc', '--edition=2024', '--test', str(ROOT/'kernel/src/native_window.rs'), '-o', str(binary)], check=True)
            subprocess.run([str(binary)], check=True)

    def test_native_reservation_geometry(self):
        artifacts = ROOT/'target/composition-tests'
        artifacts.mkdir(parents=True, exist_ok=True)
        with tempfile.TemporaryDirectory(dir=artifacts) as directory:
            binary = Path(directory)/'reservation-tests'
            subprocess.run(['rustc', '--edition=2024', '--test', str(ROOT/'tests/arm-owned-ranges/aligned.rs'), '-o', str(binary)], check=True)
            subprocess.run([str(binary)], check=True)

    def test_optional_isa_marker_does_not_invalidate_cargo_cache(self):
        artifacts = ROOT/'target/composition-tests'
        artifacts.mkdir(parents=True, exist_ok=True)
        with tempfile.TemporaryDirectory(dir=artifacts) as directory:
            fixture = Path(directory)
            (fixture/'inputs').mkdir()
            (fixture/'src').mkdir()
            (fixture/'src/lib.rs').write_text('pub fn fixture() {}')
            (fixture/'Cargo.toml').write_text('[package]\nname="optional-input-regression"\nversion="0.0.0"\nedition="2024"\n[workspace]\n')
            source = str(ROOT/'kernel/build.rs')
            (fixture/'build.rs').write_text(
                '#[allow(dead_code)] #[path = "'+source+'"] mod production;\n'
                'fn main() { let p=std::path::Path::new("inputs/arm-isa.txt"); '
                'println!("cargo:rerun-if-changed={}",production::optional_input_watch(p).display()); '
                'let out=std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap()); '
                'let counter=out.join("runs"); let n=std::fs::read_to_string(&counter).unwrap_or("0".into()).parse::<u32>().unwrap(); '
                'std::fs::write(counter,(n+1).to_string()).unwrap(); }')
            def build():
                subprocess.run(['cargo','build','--offline','--quiet'], cwd=fixture, check=True)
                counters = list((fixture/'target').rglob('runs'))
                self.assertEqual(len(counters), 1)
                return int(counters[0].read_text())
            self.assertEqual(build(), 1)
            self.assertEqual(build(), 1)
            (fixture/'inputs/arm-isa.txt').write_text('armv8-a\n')
            self.assertEqual(build(), 2)
            self.assertEqual(build(), 2)


if __name__ == '__main__':
    unittest.main()

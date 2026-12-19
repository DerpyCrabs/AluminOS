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
            fixture = Path(directory)
            (fixture/'src').mkdir()
            desktop = (ROOT/'ui/desktop').as_posix()
            native_window = (ROOT/'kernel/src/native_window.rs').as_posix()
            (fixture/'Cargo.toml').write_text(
                '[package]\nname="native-window-tests"\nversion="0.0.0"\nedition="2024"\n'
                '[workspace]\n'
                f'[dependencies]\naluminos-desktop = {{ path = "{desktop}" }}\n'
            )
            (fixture/'src/lib.rs').write_text(
                f'#[allow(dead_code)] #[path = "{native_window}"] mod native_window;\n'
            )
            subprocess.run(
                ['cargo', 'test', '--offline', '--quiet', '--target-dir', str(artifacts/'target')],
                cwd=fixture,
                check=True,
            )

    def test_native_reservation_geometry(self):
        artifacts = ROOT/'target/composition-tests'
        artifacts.mkdir(parents=True, exist_ok=True)
        with tempfile.TemporaryDirectory(dir=artifacts) as directory:
            binary = Path(directory)/'reservation-tests'
            subprocess.run(['rustc', '--edition=2024', '--test', str(ROOT/'tests/arm-owned-ranges/aligned.rs'), '-o', str(binary)], check=True)
            subprocess.run([str(binary)], check=True)

    def test_kernel_requires_the_desktop_runtime_and_libc(self):
        script = (ROOT/'kernel/build.rs').read_text()
        for name in ('libdesktop.a', 'libc.a', 'allocator-bridge.o', '--no-undefined',
                     'aluminos_libc_publish_initial_tls_v1', '_ZN5mlibc9init_libcEv'):
            self.assertIn(name, script)


if __name__ == '__main__':
    unittest.main()

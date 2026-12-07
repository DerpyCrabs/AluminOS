import importlib.util
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
SPEC = importlib.util.spec_from_file_location("qemu_linux_runner", ROOT / "scripts/qemu_linux_runner.py")
RUNNER = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(RUNNER)


class QemuLinuxRunnerTest(unittest.TestCase):
    def test_canonical_x86_kvm_hardware_profile(self):
        argv = RUNNER.build_qemu_argv(Path("/tmp/nonexistent-qemu-selfhost"), cpus=16, memory="16G", host_port=48262)
        joined = " ".join(argv)
        self.assertIn("-machine q35", joined)
        self.assertIn("-accel kvm", joined)
        self.assertIn("invtsc=on", joined)
        self.assertIn("tsc-deadline=on", joined)
        self.assertIn("vmware-cpuid-freq=on", joined)
        self.assertIn("virtio-gpu-pci", joined)
        self.assertIn("virtio-keyboard-pci", joined)
        self.assertIn("virtio-tablet-pci", joined)
        self.assertIn("virtio-net-pci", joined)
        self.assertIn("hostfwd=tcp:127.0.0.1:48262-:48162", joined)
        self.assertIn("snapshot=on", joined)
        self.assertIn("file=/tmp/nonexistent-qemu-selfhost/spcr.bin", joined)
        self.assertIn("unix:/tmp/nonexistent-qemu-selfhost/mon.sock,server,nowait", joined)

    def test_guest_port_override_matches_journal_peer(self):
        argv = RUNNER.build_qemu_argv(Path("/tmp/nonexistent-qemu-selfhost"), host_port=48262, guest_port=48262)
        self.assertIn("hostfwd=tcp:127.0.0.1:48262-:48262", " ".join(argv))

    def test_selfhost_kernel_preset_within_remote_control_arg_limit(self):
        preset = RUNNER.PRESETS["selfhost-kernel"]
        self.assertLessEqual(len(preset), 29)
        self.assertIn("/native/linux/rust/bin/cargo", preset)
        self.assertIn("--offline", preset)
        self.assertIn("--release", preset)

    def test_patch_limine_conf_uses_module_string_and_is_idempotent(self):
        sample = """timeout: 0

/AluminOS
    protocol: limine
    path: boot():/EFI/AluminOS/kernel
    module_path: boot():/EFI/AluminOS/launch-contract
    module_string: aluminos-launch-v3
    module_path: boot():/EFI/AluminOS/application-request
    module_string: aluminos-application-v1
    module_path: boot():/EFI/AluminOS/root-volume
    module_string: aluminos-root-volume-v1
"""
        once = RUNNER.patch_limine_conf(sample)
        self.assertNotIn("module_cmdline", once)
        self.assertNotIn("application-request", once)
        self.assertIn("launch-contract", once)
        self.assertIn("aluminos-launch-v3", once)
        self.assertIn("module_path: boot():/journal-key\n    module_string: aluminos-journal-key-v1", once)
        self.assertIn("module_path: boot():/journal-peer\n    module_string: aluminos-journal-peer-v1", once)
        self.assertEqual(once, RUNNER.patch_limine_conf(once))

    def test_nvme_sets_bootindex_1(self):
        argv = RUNNER.build_qemu_argv(Path("/tmp/nonexistent-qemu-selfhost"))
        self.assertIn("nvme,serial=selfhost0,drive=nvme0,bootindex=1", argv)


if __name__ == "__main__":
    unittest.main()

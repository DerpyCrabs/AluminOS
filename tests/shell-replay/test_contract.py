"""Exercise the exact functional replay admission helper before spawning QEMU."""
import importlib.util
from pathlib import Path
import sys
import unittest
sys.dont_write_bytecode = True
spec=importlib.util.spec_from_file_location('shell_replay',Path(__file__).resolve().parents[2]/'scripts/shell_replay.py')
helper=importlib.util.module_from_spec(spec);spec.loader.exec_module(helper)


def argv(target):
    return [f'/frozen/qemu-system-{target}','-machine','pc-q35-8.2,acpi=on' if target=='x86_64' else 'virt',
            '-accel','tcg' if target=='x86_64' else 'kvm','-m','8192M','-smp','1',
            '-device','virtio-gpu-pci,id=gpu','-device','virtio-keyboard-pci','-device','virtio-tablet-pci']


class Contract(unittest.TestCase):
    def test_both_exact_profiles(self):
        for target in ('aarch64','x86_64'):helper.validate(argv(target),target)

    def test_wrong_target_and_hardware_reject_before_vm(self):
        for target in ('aarch64','x86_64'):
            for name,value in [('-m','512M'),('-smp','2'),('-accel','kvm' if target=='x86_64' else 'tcg')]:
                args=argv(target);args[args.index(name)+1]=value
                with self.assertRaises(ValueError):helper.validate(args,target)
            with self.assertRaises(ValueError):helper.validate(argv(target),'x86_64' if target=='aarch64' else 'aarch64')
            with self.assertRaises(ValueError):helper.validate(argv(target)+['-smp','1'],target)
            args=argv(target);args[-1]='virtio-mouse-pci'
            with self.assertRaises(ValueError):helper.validate(args,target)
        args=argv('x86_64');args[2]='pc-i440fx-8.2'
        with self.assertRaises(ValueError):helper.validate(args,'x86_64')


if __name__=='__main__':unittest.main()

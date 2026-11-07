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
            '-accel','tcg' if target=='x86_64' else 'kvm','-m','8192M','-smp','4',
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


    def test_physical_completion_matches_key_view_and_token(self):
        adopted='Shell input adopted view=2 token=9 key=72 label=104 down=1\n'
        completed='Shell input completed view=2 token=9 status=0\n'
        self.assertIsNone(helper.key_completed(adopted,2,'h',True))
        self.assertEqual(helper.key_completed(adopted+completed,2,'h',True),9)
        for wrong in (3,1):self.assertIsNone(helper.key_completed(adopted+completed,wrong,'h',True))
        self.assertIsNone(helper.key_completed(adopted+completed.replace('token=9','token=8'),2,'h',True))
        self.assertIsNone(helper.key_completed(adopted+completed,2,'h',False))
        self.assertIsNone(helper.key_completed(adopted+completed,2,'s',True))
        for bad in (adopted+completed.replace('status=0','status=6'),adopted+completed+completed,adopted+adopted+completed):
            with self.assertRaises(ValueError):helper.key_completed(bad,2,'h',True)


if __name__=='__main__':unittest.main()

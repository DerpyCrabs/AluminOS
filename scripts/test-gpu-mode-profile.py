"""Closed replay target checks; these controls never start a VM."""
import importlib.util,sys,unittest
from pathlib import Path
sys.dont_write_bytecode=True
spec=importlib.util.spec_from_file_location('gpu_mode',Path(__file__).with_name('test-gpu-mode.py'))
mode=importlib.util.module_from_spec(spec);spec.loader.exec_module(mode)
class Profiles(unittest.TestCase):
 def args(self,target):
  return [f'/target/qemu-system-{target}','-accel','kvm' if target=='aarch64' else 'tcg','-m','512M','-smp','4',
          '-cpu','host' if target=='aarch64' else 'Nehalem-v1,tcg-tsc-deadline=on,tsc-deadline=on,tsc-frequency=1000000000,enforce',
          '-machine','virt-8.2,gic-version=3,acpi=on,secure=off,virtualization=off' if target=='aarch64' else 'pc-q35-8.2,acpi=on']
 def test_both_real_guest_targets_are_explicit(self):
  for target in ['aarch64','x86_64']:mode.validate_launch(self.args(target),target)
 def test_crossed_machine_acceleration_memory_or_cpu_count_rejected(self):
  for target in ['aarch64','x86_64']:
   for key,value in [('-accel','tcg' if target=='aarch64' else 'kvm'),('-m','8192M'),('-smp','2'),('-machine','pc-q35-9.0'),('-cpu','max')]:
    args=self.args(target);args[args.index(key)+1]=value
    with self.assertRaises(ValueError):mode.validate_launch(args,target)
   with self.assertRaises(ValueError):mode.validate_launch(self.args('x86_64' if target=='aarch64' else 'aarch64'),target)
if __name__=='__main__':unittest.main()

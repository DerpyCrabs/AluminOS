import unittest
import topology


class Topology(unittest.TestCase):
    def test_guest_and_hypervisor_must_agree_after_admission(self):
        for count in (1, 4, 64):
            qemu = [{'cpu-index': i} for i in range(count)]
            serial = f'AluminOS: SMP ONLINE cpus={count} mask={hex((1 << count) - 1)}\r\n'
            self.assertEqual(topology.validate(serial, qemu, count)['cpus'], count)
            for wrong in ('', 'AluminOS: SMP BEGIN cpus=4\n', serial * 2,
                          serial.replace('mask=0x', 'mask=0x0f')):
                with self.assertRaises(ValueError):
                    topology.validate(wrong, qemu, count)
            with self.assertRaises(ValueError):
                topology.validate(serial, qemu + qemu, count)
            with self.assertRaises(ValueError):
                topology.validate(serial, qemu, count + 1)

if __name__=='__main__':unittest.main()

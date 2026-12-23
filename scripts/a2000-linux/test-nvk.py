"""Host checks for the guest Vulkan probes."""
import ctypes as ct
import importlib
import unittest
from unittest.mock import Mock, patch

vk = importlib.import_module('check-nvk')


class Transfer(unittest.TestCase):
    def test_select_dedicated_queue(self):
        families = [vk.Family(flags=flags, count=1) for flags in (7, 5, 6, 8)]
        families.append(vk.Family(flags=4, count=0))
        with self.assertRaises(RuntimeError):
            vk.transfer_family(families)
        families.append(vk.Family(flags=4 | 8, count=2))
        self.assertEqual(vk.transfer_family(families), 5)

    def test_compatible_memory(self):
        props = vk.Memory(type_count=4)
        for i, flags in enumerate((2, 4, 6, 15)):
            props.types[i].flags = flags
        self.assertEqual(vk.memory_type(props, 15), 3)
        self.assertEqual(vk.memory_type(props, 7), 2)
        with self.assertRaises(RuntimeError):
            vk.memory_type(props, 3)

    def test_verify_copy_and_guard_regions(self):
        src = bytes(i % 251 for i in range(vk.BUFFER_SIZE))
        initial = b'\xff' * vk.BUFFER_SIZE
        start, end = vk.DST_OFFSET, vk.DST_OFFSET + vk.COPY_SIZE
        dst = bytearray(initial)
        dst[start:end] = src[vk.SRC_OFFSET:vk.SRC_OFFSET + vk.COPY_SIZE]
        vk.compare(src, dst, src, initial)
        for offset in (0, start - 1, start, end - 1, end, len(dst) - 1):
            with self.subTest(offset=offset):
                dst[offset] ^= 1
                with self.assertRaises(RuntimeError):
                    vk.compare(src, dst, src, initial)
                dst[offset] ^= 1
        with self.assertRaisesRegex(RuntimeError, 'source'):
            vk.compare(initial, dst, src, initial)


class Compute(unittest.TestCase):
    def test_require_compute_on_first_family(self):
        class Loader:
            def vkGetPhysicalDeviceQueueFamilyProperties(self, physical, count, families):
                ct.cast(count, ct.POINTER(vk.U32))[0] = len(self.queues)
                if families is not None:
                    families[:] = self.queues

        loader = Loader()
        second = vk.Family(flags=2, count=1)
        for loader.queues in ([], [vk.Family(flags=7, count=0), second],
                              [vk.Family(flags=5, count=1), second]):
            with self.assertRaisesRegex(RuntimeError, 'family 0'):
                vk.device_family(loader, vk.Ptr(1), compute=True)
        loader.queues = [vk.Family(flags=7, count=1), vk.Family(flags=4, count=1)]
        self.assertEqual(vk.device_family(loader, vk.Ptr(1), compute=True), 0)
        self.assertEqual(vk.device_family(loader, vk.Ptr(1)), 1)

    def test_result_and_guards(self):
        start, end = 4096, 4096 + 4 * 4096
        initial = vk.source_pattern(0xa2000001)[:end + 4096]
        result = bytearray(initial)
        for i in range(4096):
            position = start + i * 4
            word = int.from_bytes(initial[position:position + 4], 'little')
            value = ((word * 1664525 + 1013904223) ^ (i << 12)) % (1 << 32)
            result[position:position + 4] = value.to_bytes(4, 'little')
        vk.check_compute(initial, result)
        with self.assertRaisesRegex(RuntimeError, 'word 0'):
            vk.check_compute(initial, initial)
        for position in (0, start - 1, start, start + 255, start + 256, start + 8192,
                         end - 1, end, len(result) - 1):
            result[position] ^= 0x80
            error = f'word {(position - start) // 4} ' if start <= position < end else 'guard'
            with self.subTest(position=position), self.assertRaisesRegex(RuntimeError, error):
                vk.check_compute(initial, result)
            result[position] ^= 0x80


class Isolation(unittest.TestCase):
    def test_interleaving_and_timeline(self):
        steps = []
        checks = []

        class Client:
            def __init__(self, _vk, physical, family, props, index, *stacks):
                self.device = self.queue = vk.Ptr(index + 1)
                self.index = index
                self.point = 0

            def copy(self, _vk, family, objects, offset, size, point):
                self.point = point
                steps.append((self.index, offset, size, point))

            def verify(self, _vk, index):
                checks.append((len(steps), index))

        loader = Mock()
        loader.vkQueueWaitIdle.return_value = 0
        with patch.object(vk, 'TransferClient', Client), patch.object(vk, 'bind_device'), \
                patch.object(vk, 'device_family', return_value=1), patch('builtins.print') as output:
            vk.isolation(loader, vk.Ptr(1))
        self.assertEqual(steps, [(0, 0, 65536, 0x100000001), (1, 0, 32768, 0x200000001),
                                 (0, 131072, 49152, 0x100000002), (1, 131072, 16384, 0x200000002)])
        self.assertEqual(checks, [(step, i) for step in range(5) for i in range(2)])
        output.assert_called_once_with('A2000: NVK ISOLATION PASS devices=2 family=1 copies=4 '
                                       'order=ABAB timeline=4294967298,8589934594')

    def test_reject_stale_peer_and_counter_truncation(self):
        class Client(vk.TransferClient):
            def __init__(self):
                self.device, self.timeline = vk.Ptr(1), vk.Ptr(2)
                self.original = vk.source_pattern(0xa2000001)
                self.expected = bytearray(b'\x5a' * vk.BUFFER_SIZE)
                self.a = ct.create_string_buffer(self.original)
                self.b = ct.create_string_buffer(bytes(self.expected))
                self.point = 0x200000001

        class Loader:
            def vkGetSemaphoreCounterValue(self, device, semaphore, out):
                ct.cast(out, ct.POINTER(vk.U64))[0] = self.value
                return 0

        client, loader = Client(), Loader()
        loader.value = client.point
        client.verify(loader, 1)
        for bad in (1, 0x100000001, client.point + 1):
            loader.value = bad
            with self.assertRaisesRegex(RuntimeError, 'timeline'):
                client.verify(loader, 1)
        loader.value = client.point
        client.b[-2] = b'\x00'
        with self.assertRaisesRegex(RuntimeError, 'destination'):
            client.verify(loader, 1)
        client.a[0] = b'\xff'
        with self.assertRaisesRegex(RuntimeError, 'source'):
            client.verify(loader, 1)


class Wayland(unittest.TestCase):
    def test_present_results(self):
        for result in (0, 1000001003):
            vk.check_present(lambda: result)
        for result in (1, 2, -1000001004):
            with self.assertRaises(RuntimeError):
                vk.check_present(lambda: result)

    def test_bgra_frames(self):
        def pixel(x, y):
            offset = 4 * (y * 640 + x)
            return int.from_bytes(data[offset:offset + 4], 'little')

        for frame, circle, diamond, sign in ((1, 160, 480, 1), (2, 480, 160, -1)):
            data = vk.pattern(frame)
            self.assertEqual(len(data), 640 * 384 * 4)
            self.assertEqual(pixel(8, 8), 0xff101820)
            self.assertEqual(pixel(631, 375), 0xff101820)
            self.assertEqual(pixel(circle, 192), 0xffff7030)
            self.assertEqual(pixel(diamond, 192), 0xff20c8e0)
            self.assertEqual(pixel(circle + 65, 257), 0xffff7030)
            self.assertEqual(pixel(diamond + 65, 257), 0xff101820)
            self.assertEqual(pixel(320 + 28 * sign, 192), 0xfff3fbff)
            self.assertEqual(pixel(320 - 28 * sign, 192), 0xff101820)


if __name__ == '__main__':
    unittest.main()

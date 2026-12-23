"""Host-side Nova render probe tests without a GPU."""
from contextlib import nullcontext
import ctypes as ct
import errno
import importlib
import os
import unittest
from unittest.mock import Mock, mock_open, patch

probe = importlib.import_module('check-render')


class Discovery(unittest.TestCase):
    def setUp(self):
        self.dev_id = os.makedev(226, 130)
        self.sysfs = '/sys/devices/pci0000:00/0000:02:00.0/drm/renderD130'
        self.listed = [self.device(b'/dev/dri/renderD128'), self.device()]
        self.direct = self.device()
        self.status = 0
        self.lib = Mock()
        self.lib.drmGetDevices2.side_effect = self.enumerate
        self.lib.drmGetDeviceFromDevId.side_effect = self.lookup

    @staticmethod
    def device(path=b'/dev/dri/renderD130'):
        nodes = (ct.c_char_p * 3)(b'/dev/dri/card2', None, path)
        return probe.DrmDevice(nodes, 5, 0, ct.pointer(probe.PciBus(0, 2, 0, 0)),
                               ct.pointer(probe.PciDevice(0x10de, 0x2531)))

    def enumerate(self, flags, devices, capacity):
        self.assertEqual(flags, 0)
        if devices is not None:
            self.assertEqual(capacity, len(self.listed))
            for i, device in enumerate(self.listed):
                devices[i] = ct.pointer(device)
        else:
            self.assertEqual(capacity, 0)
        return len(self.listed)

    def lookup(self, dev_id, flags, device):
        self.assertEqual((dev_id, flags), (self.dev_id, 0))
        if not self.status:
            device[0] = ct.pointer(self.direct)
        return self.status

    def discover(self):
        def stat(path):
            return Mock(st_rdev=os.makedev(226, int(path[-3:])))

        with patch.object(probe.ct, 'CDLL', return_value=self.lib), \
                patch.object(probe.os, 'fstat', return_value=Mock(st_rdev=self.dev_id)), \
                patch.object(probe.os, 'stat', side_effect=stat), \
                patch.object(probe.os.path, 'realpath', return_value=self.sysfs), \
                patch('builtins.print') as output:
            probe.discover(10)
        output.assert_called_with('A2000: LIBDRM PASS pci=0000:02:00.0 id=10de:2531 render=226:130')

    def test_pci_identity_and_multiple_nodes(self):
        self.assertEqual(ct.sizeof(probe.DrmDevice), 32)
        self.listed[0].deviceinfo.contents.vendor_id = 0x8086
        self.discover()
        self.lib.drmFreeDevices.assert_called_once()
        self.lib.drmFreeDevice.assert_called_once()

    def test_no_enumerated_devices(self):
        self.listed.clear()
        with self.assertRaisesRegex(RuntimeError, 'discovery failed'):
            self.discover()
        self.lib.drmFreeDevices.assert_not_called()
        self.lib.drmFreeDevice.assert_called_once()

    def test_lookup_failed(self):
        self.status = -errno.ENODEV
        with self.assertRaisesRegex(RuntimeError, 'discovery failed'):
            self.discover()
        self.lib.drmFreeDevices.assert_called_once()
        self.lib.drmFreeDevice.assert_not_called()

    def test_unrelated_node(self):
        self.direct = self.listed[0]
        with self.assertRaisesRegex(RuntimeError, 'wrong render node'):
            self.discover()

    def test_unavailable_render_node(self):
        self.listed[1].available_nodes = 1
        with self.assertRaisesRegex(RuntimeError, 'drmGetDevices2 returned'):
            self.discover()

    def test_wrong_device(self):
        self.direct.deviceinfo.contents.device_id = 0x2684
        with self.assertRaisesRegex(RuntimeError, 'unexpected PCI ID 10de:2684'):
            self.discover()
        self.lib.drmFreeDevices.assert_called_once()
        self.lib.drmFreeDevice.assert_called_once()

    def test_not_pci(self):
        self.listed[1].bustype = 2
        with self.assertRaisesRegex(RuntimeError, 'missing libdrm PCI'):
            self.discover()

    def test_disagreeing_pci_addresses(self):
        self.direct.businfo.contents.bus = 3
        with self.assertRaisesRegex(RuntimeError, 'drmGetDevices2 returned'):
            self.discover()

    def test_wrong_sysfs_device(self):
        self.sysfs = '/sys/devices/pci0000:00/0000:03:00.0/drm/renderD130'
        with self.assertRaisesRegex(RuntimeError, 'does not match sysfs'):
            self.discover()


class Render(unittest.TestCase):
    def setUp(self):
        self.calls = []
        self.closed = False
        self.length = ct.sizeof(probe.Gpu)
        self.gpu = probe.Gpu(0x17, 0x176, 5 << 30, 256 << 20, b'NVIDIA RTX A2000')
        self.size = 2 * os.sysconf('SC_PAGE_SIZE')
        self.stale_error = errno.ENOENT
        self.handle = 7

    def ioctl(self, fd, command, arg):
        self.assertEqual(fd, 10)
        self.calls.append(command)
        if command == probe.INFO:
            self.assertEqual(arg.id, 0)
            if arg.data:
                self.assertEqual(arg.size, ct.sizeof(self.gpu))
                ct.memmove(arg.data, ct.addressof(self.gpu), ct.sizeof(self.gpu))
            else:
                self.assertEqual(arg.size, 0)
            arg.size = self.length
        elif command == probe.GEM_CREATE:
            self.assertEqual(arg.size, os.sysconf('SC_PAGE_SIZE') + 1)
            self.assertEqual((arg.handle, arg.pad), (0, 0))
            arg.handle = self.handle
        else:
            self.assertEqual((arg.handle, arg.pad), (self.handle, 0))
            if command == probe.GEM_CLOSE:
                self.assertFalse(self.closed)
                self.closed = True
            elif command == probe.GEM_INFO:
                if self.closed and self.stale_error:
                    raise OSError(self.stale_error, 'stale handle')
                arg.size = self.size
            else:
                self.fail('unexpected ioctl')
        return 0

    def check(self):
        with patch.object(probe.fcntl, 'ioctl', self.ioctl), patch('builtins.print'):
            probe.check(10)

    def test_roundtrip(self):
        self.assertEqual((ct.sizeof(probe.Info), ct.sizeof(probe.Gpu),
                          ct.sizeof(probe.Gem), ct.sizeof(probe.Close)), (16, 168, 16, 8))
        self.check()
        self.assertEqual(self.calls, [0xc0106440, 0xc0106440, 0xc0106441,
                                     0xc0106442, 0x40086409, 0xc0106442])

    def test_wrong_chip(self):
        self.gpu.chipid = 0x177
        with self.assertRaises(RuntimeError):
            self.check()
        self.assertNotIn(probe.GEM_CREATE, self.calls)

    def test_abi_mismatch(self):
        self.length += 8
        with self.assertRaises(RuntimeError):
            self.check()
        self.assertEqual(self.calls, [probe.INFO])

    def test_null_handle(self):
        self.handle = 0
        with self.assertRaises(RuntimeError):
            self.check()
        self.assertFalse(self.closed)

    def test_invalid_size_still_closes(self):
        self.size -= 1
        with self.assertRaises(RuntimeError):
            self.check()
        self.assertTrue(self.closed)

    def test_still_valid_after_close(self):
        self.stale_error = None
        with self.assertRaises(RuntimeError):
            self.check()

    def test_unrelated_error_after_close(self):
        self.stale_error = errno.EIO
        with self.assertRaises(OSError):
            self.check()


class GemCopy(unittest.TestCase):
    def setUp(self):
        self.objects = {10: {}, 11: {}}
        self.copies = []
        self.missing = []
        self.invalid = []
        self.fault = None

    def mmap(self, fd, size, offset):
        data = self.objects[fd][offset // 4096]
        self.assertEqual(len(data), size)
        return nullcontext(data)

    def ioctl(self, fd, command, obj):
        live = self.objects[fd]
        if command == probe.GEM_CREATE:
            obj.handle = len(live) + 1
            live[obj.handle] = bytearray(obj.size)
        elif command == probe.GEM_MAP:
            obj.size = obj.handle * 4096
        elif command == probe.GEM_CLOSE:
            del live[obj.handle]
        else:
            self.assertEqual(command, 0xc0206444)
            source, dest = live.get(obj.src_handle), live.get(obj.dst_handle)
            start, target, n = obj.src_offset, obj.dst_offset, obj.bytes
            if source is None or dest is None:
                self.missing.append((fd, source is None, dest is None))
                raise OSError(errno.EINVAL if self.fault == 'wrong errno' else errno.ENOENT, 'handle')
            if (source is dest or obj.flags or (start | target | n) % 4 or
                    not 4 <= n <= 131072 or start + n > len(source) or target + n > len(dest)):
                self.invalid.append((start, target, n))
                if self.fault == 'accepted':
                    return 0
                if self.fault == 'clobbered':
                    dest[0] ^= 1
                raise OSError(errno.EINVAL, 'copy arguments')
            self.copies.append((obj.src_handle, obj.dst_handle, n, bytes(source[:4])))
            if self.fault != 'skipped':
                dest[target:target + n] = source[start:start + n]
            if self.fault == 'source':
                source[0] ^= 1
            if self.fault == 'prefix':
                dest[target - 1] ^= 1
            if self.fault == 'suffix':
                dest[target + n] ^= 1
        return 0

    def check(self):
        other = mock_open()
        other.return_value.fileno.return_value = 11
        with patch.object(probe.fcntl, 'ioctl', self.ioctl), patch.object(probe.mmap, 'mmap', self.mmap), \
                patch('builtins.open', other), patch('builtins.print') as output:
            probe.check_copy(10, '/dev/dri/renderD128')
        output.assert_called_once_with('A2000: GEM_COPY PASS pairs=2 copies=8 max=131072 rejected=15')

    def tearDown(self):
        self.assertEqual(self.objects, {10: {}, 11: {}})

    def test_roundtrip(self):
        self.assertEqual(ct.sizeof(probe.Copy), 32)
        self.assertEqual([getattr(probe.Copy, name).offset for name in
                          ('src_handle', 'dst_handle', 'src_offset', 'dst_offset', 'bytes', 'flags')],
                         [0, 4, 8, 16, 24, 28])
        self.check()
        self.assertEqual([copy[:2] for copy in self.copies], [(1, 2), (3, 4)] * 4)
        self.assertEqual(len({copy[3] for copy in self.copies}), 8)
        self.assertTrue({4, 131072} <= {copy[2] for copy in self.copies})
        self.assertIn(((1 << 64) - 4, 0, 8), self.invalid)
        self.assertIn((0, (1 << 64) - 4, 8), self.invalid)
        self.assertCountEqual(self.missing, [(fd, source, not source) for fd in (10, 11)
                                             for source in (False, True)])

    def test_corruption(self):
        for self.fault in ('source', 'prefix', 'suffix', 'skipped'):
            with self.subTest(fault=self.fault), self.assertRaisesRegex(RuntimeError, 'GEM_COPY mismatch'):
                self.check()

    def test_invalid_requests(self):
        for self.fault in ('accepted', 'clobbered'):
            with self.subTest(fault=self.fault), self.assertRaisesRegex(RuntimeError, 'invalid GEM_COPY'):
                self.check()
        self.fault = 'wrong errno'
        with self.assertRaises(OSError):
            self.check()


class Vulkan(unittest.TestCase):
    def test_device_identity(self):
        vk = importlib.import_module('check-nvk')
        props = vk.Properties(vendor=0x10de, device=0x2531, kind=2, name=b'NVIDIA RTX A2000')
        driver = vk.Driver(id=24, name=b'NVK')
        drm = vk.Drm(has_render=1, major=226, minor=128)
        pci = vk.Pci(bus=1)
        with patch.object(os.path, 'realpath', return_value='/sys/devices/0000:01:00.0/drm/renderD128'), patch('builtins.print'):
            check = lambda: vk.verify(props, driver, drm, pci, os.makedev(226, 128))
            check()
            for item, field, bad in [(drm, 'minor', 129), (drm, 'has_render', 0), (pci, 'bus', 2),
                                     (driver, 'name', b'llvmpipe'), (driver, 'id', 0),
                                     (props, 'device', 0x2684), (props, 'kind', 4)]:
                with self.subTest(field=field):
                    good = getattr(item, field)
                    setattr(item, field, bad)
                    with self.assertRaises(RuntimeError):
                        check()
                    setattr(item, field, good)


if __name__ == '__main__':
    unittest.main()

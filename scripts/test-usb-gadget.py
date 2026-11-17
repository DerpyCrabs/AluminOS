import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch
import usb_gadget as gadget


class Preparation(unittest.TestCase):
    def test_preparation_never_loads_modules(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            with patch.object(gadget.platform, 'release', return_value='7.3.1-test'), \
                 patch.object(gadget, 'module_path', return_value=Path('/lib/test.ko')), \
                 patch.object(gadget.subprocess, 'check_output', return_value='7.3.1-test SMP'), \
                 patch.object(gadget.subprocess, 'run') as run:
                result = gadget.prepare(root)
            run.assert_not_called()
            self.assertFalse(result['loaded'])
            self.assertEqual(len(result['prerequisites']), 4)
            self.assertEqual(json.loads((root / 'target/usb-gadget/7.3.1-test/preparation.json').read_text()), result)

    def test_each_missing_module_fails(self):
        for index in range(4):
            with tempfile.TemporaryDirectory() as tmp:
                with patch.object(gadget.platform, 'release', return_value='7.3.1-test'), \
                     patch.object(gadget, 'module_path', side_effect=[Path('/lib/a')] * index + [None]), \
                     patch.object(gadget.subprocess, 'check_output', return_value='7.3.1-test SMP'), \
                     self.assertRaisesRegex(RuntimeError, 'Required gadget'):
                    gadget.prepare(Path(tmp))
                self.assertFalse(list(Path(tmp).rglob('preparation.json')))

    def test_wrong_vermagic_is_rejected(self):
        with tempfile.TemporaryDirectory() as tmp:
            with patch.object(gadget.platform, 'release', return_value='7.3.1-test'), \
                 patch.object(gadget, 'module_path', return_value=Path('/lib/a')), \
                 patch.object(gadget.subprocess, 'check_output', return_value='7.3.0 SMP'), \
                 self.assertRaisesRegex(RuntimeError, 'vermagic'):
                gadget.prepare(Path(tmp))
            self.assertFalse(list(Path(tmp).rglob('preparation.json')))

    def test_port_selection_never_takes_occupied_or_superspeed_port(self):
        header = 'hub port sta spd dev sockfd local_busid\n'
        occupied = 'hs 0000 006 003 00000001 000010 1-1\n'
        superspeed = 'ss 0008 004 000 00000000 000000 0-0\n'
        free = 'hs 0003 004 000 00000000 000000 0-0\n'
        self.assertEqual(gadget.free_port(header + occupied + superspeed + free), 3)
        for data in (header, header + occupied, header + superspeed, ''):
            with self.assertRaisesRegex(RuntimeError, 'No free'):
                gadget.free_port(data)

    def test_transport_cleanup_and_repeated_close(self):
        with tempfile.TemporaryDirectory() as tmp:
            transport = gadget.LocalUsbIp('unused')
            transport.host = Path(tmp)
            transport.port = 3
            transport.sockets = list(gadget.socket.socketpair())
            transport.exported = True
            transport.close()
            self.assertEqual((Path(tmp) / 'detach').read_text(), '3\n')
            self.assertEqual(transport.sockets, [])
            transport.close()

    def test_failed_attach_closes_exported_socket_pair(self):
        with tempfile.TemporaryDirectory() as tmp:
            transport = gadget.LocalUsbIp('unused')
            transport.host = Path(tmp) / 'host'
            transport.udc = Path(tmp) / 'udc'
            transport.host.mkdir()
            transport.udc.mkdir()
            (transport.host / 'status').write_text('header\nhs 0000 004 000 00000000 000000 0-0\n')
            # A directory at attach forces failure after gadget export succeeds.
            (transport.host / 'attach').mkdir()
            with self.assertRaises(IsADirectoryError):
                transport.connect()
            self.assertTrue(transport.exported)
            endpoints = transport.sockets.copy()
            transport.close()
            self.assertTrue(all(endpoint.fileno() == -1 for endpoint in endpoints))
            self.assertFalse(transport.exported)
            self.assertFalse((transport.host / 'detach').exists())

    def test_cleanup_removes_only_owned_directories_and_links(self):
        with tempfile.TemporaryDirectory() as tmp:
            fixture = gadget.CompositeGadget()
            fixture.path = Path(tmp)
            unrelated = fixture.path / 'other-gadget'
            unrelated.mkdir()
            owned = fixture.path / 'owned'
            fixture.mkdir(owned)
            link = fixture.path / 'owned-link'
            link.symlink_to(owned)
            fixture.links.append(link)
            fixture.close()
            fixture.close()
            self.assertTrue(unrelated.is_dir())
            self.assertFalse(owned.exists())
            self.assertFalse(link.is_symlink())


if __name__ == '__main__':
    unittest.main()

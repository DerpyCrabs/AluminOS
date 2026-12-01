import hmac
import io
from pathlib import Path
import tempfile
import unittest
from unittest.mock import MagicMock, patch
from remote_control import control, BootArchive, MonitorPeers, query_peer, renew_boot, decode_journal


class ControlRetryTest(unittest.TestCase):
    def test_pointer_authenticates_both_coordinates_and_button(self):
        key, nonce = bytes(range(32)), bytes(reversed(range(32)))
        payload = b'queued\n'
        size = len(payload).to_bytes(4, 'big')
        op = bytes([14])
        response_tag = hmac.digest(key, b'AluminOS control response v1' + nonce + op + size + payload, 'sha256')
        connection = MagicMock()
        connection.makefile.return_value = io.BytesIO(nonce + size + payload + response_tag)
        self.assertEqual(control(connection, key, 'pointer', pointer=(0x1234, 0xabcd, 2)), payload)
        body = op + bytes.fromhex('1234abcd02')
        tag = hmac.digest(key, b'AluminOS control request v1' + nonce + body, 'sha256')
        self.assertEqual([call.args[0] for call in connection.sendall.call_args_list], [body + tag, b'!'])

    def test_follow_resumes_on_alternate_and_remembers_working_path(self):
        wired = ('wired', 1)
        wireless = ('wireless', 1)
        peers = MonitorPeers([wired, wireless], bytes(32))
        identity = bytes(range(16))
        with patch('remote_control.query_peer', side_effect=[TimeoutError(), b'first', b'next']) as query:
            self.assertEqual(peers.query('follow', 17, identity), b'first')
            self.assertEqual(peers.query('follow', 22, identity), b'next')
            self.assertEqual([call.args for call in query.call_args_list], [
                (wired, bytes(32), 'follow', 17, identity),
                (wireless, bytes(32), 'follow', 17, identity),
                (wireless, bytes(32), 'follow', 22, identity),
            ])

    def test_watchdog_renews_on_alternate_in_one_transaction(self):
        peers = MonitorPeers([('wired', 1), ('wireless', 1)], bytes(32))
        identity = bytes(range(16))
        with patch('remote_control.query_peer', side_effect=[TimeoutError(), b'\x01'+identity,
                                                            b'\x00'+bytes(16)]) as query:
            self.assertEqual(renew_boot(peers, None), identity)
            with self.assertRaisesRegex(SystemExit, 'supervised boot ended'):
                renew_boot(peers, identity)
            self.assertEqual(query.call_args_list[-1].args, (('wireless',1), bytes(32), 'renew-boot', 0, identity))

    def test_supervisor_rebinds_to_authenticated_new_boot(self):
        old, new = bytes([1])*16, bytes([2])*16
        paths = MagicMock()
        paths.query.side_effect = [bytes([0])+new, bytes([1])+new]
        self.assertEqual(renew_boot(paths, old, follow_reboots=True), new)
        self.assertEqual([c.kwargs['boot_id'] for c in paths.query.call_args_list], [old, new])

    def test_refused_connect_retries_before_reboot(self):
        with patch('remote_control.socket.create_connection', side_effect=[ConnectionRefusedError(), MagicMock()]) as connect, patch('remote_control.control', return_value=b'reboot') as control:
            self.assertEqual(query_peer(('localhost', 1), bytes(32), 'reboot'), b'reboot')
            self.assertEqual(connect.call_count, 2)
            control.assert_called_once()

    def test_failure_after_command_never_replays_reboot(self):
        with patch('remote_control.socket.create_connection') as connect, patch('remote_control.control', side_effect=ConnectionResetError()):
            with self.assertRaises(ConnectionResetError):
                query_peer(('localhost', 1), bytes(32), 'reboot')
            connect.assert_called_once()


class BootArchiveTest(unittest.TestCase):
    def test_fatal_is_independent_of_log_offset_and_survives_restart(self):
        with tempfile.TemporaryDirectory() as tmp:
            archive = BootArchive(Path(tmp))
            identity = bytes(range(16))
            archive.select(identity)
            header = (65536).to_bytes(8, 'big') + identity
            trace = b'x' * 1024
            self.assertEqual(decode_journal(header + len(trace).to_bytes(2, 'big') + trace),
                             (header, trace))
            result, fault = decode_journal(header + b'\0\x05fatal' + b'older messages')
            self.assertEqual(result, header + b'older messages')
            archive.fatal(fault)
            resumed = BootArchive(Path(tmp))
            self.assertEqual(resumed.select(identity), 0)
            self.assertEqual(resumed.path.with_suffix('.fatal').read_bytes(), b'fatal')
            for index in range(3):
                resumed.select(bytes([index + 1]) * 16)
            self.assertFalse((Path(tmp) / (identity.hex() + '.fatal')).exists())
            with self.assertRaises(ValueError):
                decode_journal(header + b'\0\x05bad')

    def test_last_empty_reply_preserves_loss_across_restart(self):
        with tempfile.TemporaryDirectory() as tmp:
            archive = BootArchive(Path(tmp))
            identity = bytes(range(16))
            archive.select(identity)
            archive.append(0, b"boot")
            archive.append(9, b"")
            resumed = BootArchive(Path(tmp))
            self.assertEqual(resumed.select(identity), 9)
            resumed.append(9, b"after")
            self.assertEqual(resumed.path.with_suffix(".gaps").read_text(), "4 9\n")
            self.assertEqual(resumed.path.read_bytes(), b"boot" + bytes(5) + b"after")

    def test_resume_gap_and_rotation(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            archive = BootArchive(root)
            ids = [n.to_bytes(16, 'big') for n in range(4)]
            for identity in ids:
                self.assertEqual(archive.select(identity), 0)
                archive.append(0, b'first')
            self.assertEqual({p.stem for p in root.iterdir()}, {n.hex() for n in ids[1:]})
            resumed = BootArchive(root)
            self.assertEqual(resumed.select(ids[-1]), 5)
            resumed.append(7, b'last')
            self.assertEqual(resumed.path.read_bytes(), b'first\0\0last')
            self.assertEqual(resumed.path.with_suffix('.gaps').read_text(), '5 7\n')
            with self.assertRaisesRegex(ValueError, 'backwards'):
                resumed.append(3, b'duplicate')


if __name__ == '__main__':
    unittest.main()

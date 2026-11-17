import json
from pathlib import Path
import socket
import struct
import subprocess
import tempfile
import time
import unittest
from nvme_delay import Backend, FLAGS, MAGIC, receive


class Delay(unittest.TestCase):
    def test_real_qemu_client_late_write_reply_and_readback(self):
        with tempfile.TemporaryDirectory() as tmp:
            root=Path(tmp); image=root/'disk.raw'; image.write_bytes(bytes(4096))
            backend=Backend(image, root/'events.jsonl', delay=.15, sector=1)
            try:
                start=time.monotonic()
                result=subprocess.run(['qemu-io','-f','raw','-c','write -P 167 512 512','-c','flush','-c','write -P 168 512 512','-c','read -P 168 512 512',f'nbd+unix:///?socket={backend.path}'],capture_output=True,text=True,timeout=5)
                self.assertEqual(result.returncode,0,result.stdout+result.stderr)
                self.assertGreaterEqual(time.monotonic()-start,.15)
                backend.thread.join(timeout=2)
                self.assertIsNone(backend.error)
            finally:
                backend.close()
            self.assertEqual(image.read_bytes(),bytes(512)+bytes([168])*512+bytes(3072))
            events=[json.loads(line) for line in (root/'events.jsonl').read_text().splitlines()]
            self.assertEqual([e['event'] for e in events],['target-write','persisted-before-delay','delay-finished','target-write','disconnected'])
            self.assertGreaterEqual(events[2]['time_ns']-events[1]['time_ns'],150_000_000)

    def test_bounds_and_shutdown_during_delayed_reply(self):
        with tempfile.TemporaryDirectory() as tmp:
            root=Path(tmp); image=root/'disk.raw'; image.write_bytes(bytes(4096))
            backend=Backend(image,root/'events.jsonl',delay=3,sector=1)
            connection=socket.socket(socket.AF_UNIX,socket.SOCK_STREAM)
            try:
                connection.connect(backend.path);receive(connection,18)
                connection.sendall(struct.pack('>I',3)+struct.pack('>QII',MAGIC,1,0))
                self.assertEqual(struct.unpack('>QH',receive(connection,10)),(4096,FLAGS))
                connection.sendall(struct.pack('>IHHQQI',0x25609513,0,0,8,4096,512))
                self.assertEqual(struct.unpack('>IIQ',receive(connection,16)),(0x67446698,22,8))
                connection.sendall(struct.pack('>IHHQQI',0x25609513,0,1,9,512,512)+bytes([42])*512)
                deadline=time.monotonic()+2
                while 'persisted-before-delay' not in (root/'events.jsonl').read_text():
                    if time.monotonic()>deadline:self.fail('write never reached file')
                    time.sleep(.005)
                start=time.monotonic();backend.close()
                self.assertLess(time.monotonic()-start,1)
                self.assertEqual(image.read_bytes()[512:1024],bytes([42])*512)
                self.assertNotIn('delay-finished',(root/'events.jsonl').read_text())
            finally:
                connection.close()
                backend.close()

    def test_malformed_options_fail_closed_and_unused_server_joins(self):
        with tempfile.TemporaryDirectory() as tmp:
            root=Path(tmp);image=root/'disk.raw';image.write_bytes(bytes(4096))
            backend=Backend(image,root/'bad.jsonl',sector=1)
            try:
                with socket.socket(socket.AF_UNIX,socket.SOCK_STREAM) as connection:
                    connection.connect(backend.path);receive(connection,18)
                    connection.sendall(struct.pack('>I',3)+struct.pack('>QII',0,1,0))
                    self.assertEqual(connection.recv(1),b'')
                backend.thread.join(timeout=1)
                self.assertIn('invalid NBD option',backend.error)
            finally:
                backend.close();backend.close()
            backend=Backend(image,root/'unused.jsonl',sector=1)
            backend.close()
            self.assertFalse(backend.thread.is_alive())
            self.assertFalse(Path(backend.path).exists())

if __name__=='__main__':unittest.main()

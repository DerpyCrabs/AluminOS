import json
from pathlib import Path
import socket
import struct
import tempfile
import unittest
from usbip_fixture import receive_exact
from usbip_worker import Worker


def wire(sequence=1, endpoint=0, incoming=0, length=0, setup=bytes(8)):
    return struct.pack('!5IIiiii8s',1,sequence,1,incoming,endpoint,0,length,0,0,0,setup)


class Lifecycle(unittest.TestCase):
    def test_live_audio_forwarded_before_reply_and_closed_at_alternate_zero(self):
        class Sink:
            def __init__(self):self.pcm=[];self.ends=0;self.closed=False
            def feed(self,pcm):
                if pcm:self.pcm.append(pcm)
            def end(self):self.ends+=1
            def close(self):self.closed=True
        sink=Sink();self.worker.audio=sink
        for sequence,setup in enumerate((struct.pack('<BBHHH',0,9,1,0,0),struct.pack('<BBHHH',1,11,1,1,0)),1):
            self.worker.client.sendall(wire(sequence,setup=setup));receive_exact(self.worker.client,48)
        pcm=bytes(range(192))
        header=struct.pack('!5IIiiii8s',1,3,1,0,1,0,192,0,1,1,bytes(8))
        self.worker.client.sendall(header+pcm+struct.pack('!IIIi',0,192,0,0))
        receive_exact(self.worker.client,64)
        self.assertEqual(sink.pcm,[pcm])
        before=sink.ends
        self.worker.client.sendall(wire(4,setup=struct.pack('<BBHHH',1,11,0,1,0)))
        receive_exact(self.worker.client,48);self.assertEqual(sink.ends,before+1)
        self.worker.close();self.assertTrue(sink.closed)

    def setUp(self):
        self.directory=tempfile.TemporaryDirectory()
        self.worker=Worker(bytes(1024),self.directory.name)
        self.worker.client.settimeout(2)
    def tearDown(self):
        if self.worker.thread.is_alive():self.worker.close()
        self.directory.cleanup()

    def test_control_and_pending_read_shutdown_preserves_evidence(self):
        self.worker.client.sendall(wire(setup=struct.pack('<BBHHH',0,9,1,0,0)))
        reply=receive_exact(self.worker.client,48)
        self.assertEqual(struct.unpack('!i',reply[20:24])[0],0)
        self.worker.client.sendall(wire(2,3,1,8))
        # A following control response establishes the first request was read.
        self.worker.client.sendall(wire(3,setup=struct.pack('<BBHHH',0x80,8,0,0,1),incoming=1,length=1))
        reply=receive_exact(self.worker.client,49)
        self.assertEqual(reply[48:],b'\1')
        self.assertEqual(self.worker.state()['pending'],1)
        self.worker.close()
        result=json.loads((Path(self.directory.name)/'result.json').read_text())
        self.assertTrue(result['worker_joined']);self.assertFalse(result['errors'])
        self.assertEqual((Path(self.directory.name)/'disk.raw').read_bytes(),bytes(1024))

    def test_invalid_wire_wakes_reader_and_records_failure(self):
        self.worker.client.sendall(bytes(48))
        self.assertEqual(self.worker.client.recv(1),b'')
        self.worker.close()
        result=json.loads((Path(self.directory.name)/'result.json').read_text())
        self.assertTrue(result['worker_joined']);self.assertEqual(len(result['errors']),1)

    def test_partial_request_shutdown_joins_without_error(self):
        self.worker.client.sendall(wire()[:17])
        self.worker.close()
        self.assertFalse(self.worker.thread.is_alive());self.assertFalse(self.worker.errors)

    def test_input_requires_every_interface_claimed(self):
        path=Path(self.directory.name)/'1-1';path.mkdir();self.worker.path=path
        with self.assertRaises(RuntimeError):self.worker.keyboard(bytes(8))
        driver=Path(self.directory.name)/'usbfs';driver.mkdir()
        for n in range(4):
            interface=path/f'1-1:1.{n}';interface.mkdir();(interface/'driver').symlink_to(driver)
        self.worker.keyboard(bytes(8));self.assertEqual(len(self.worker.device.reports),1)
        (path/'1-1:1.2'/'driver').unlink()
        with self.assertRaises(RuntimeError):self.worker.keyboard(bytes(8))
        self.assertEqual(len(self.worker.device.reports),1)
        self.worker.close()


if __name__=='__main__':unittest.main()

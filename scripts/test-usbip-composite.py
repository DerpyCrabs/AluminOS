import errno
import struct
import unittest
from dataclasses import replace
from unittest.mock import patch
from usbip_fixture import Unlink
from usbip_fixture import Submit, IsoPacket, completion
from usbip_composite import Composite, Session, configuration
from usb_gadget import KEYBOARD_REPORT


def setup(kind, command, value=0, index=0, length=0):
    return struct.pack('<BBHHH',kind,command,value,index,length)


def request(ep, direction=0, payload=b'', length=None, packets=()):
    return Submit(1,1,direction,ep,0,len(payload) if length is None else length,
                  0,1,bytes(8),payload,packets,len(packets))


def cbw(cdb, length=0, incoming=False, tag=7):
    return struct.pack('<4sIIBBB16s',b'USBC',tag,length,0x80 if incoming else 0,0,len(cdb),cdb)


def rw(write=False, lba=1, blocks=1):
    return bytes([0x2a if write else 0x28,0])+struct.pack('>I',lba)+b'\0'+struct.pack('>H',blocks)+b'\0'


class Device(unittest.TestCase):
    def test_two_bot_interfaces_own_separate_media_and_reset_state(self):
        d=Composite(bytes(1024),second_media=bytes(1024));d.control(setup(0,9,1))
        self.assertEqual(d.config[4],5)
        for ep in (2,4):
            self.assertEqual(d.transfer(request(ep,payload=cbw(rw(True),512))),{})
            self.assertEqual(d.transfer(request(ep,payload=bytes([ep])*256)),{})
        self.assertEqual(d.control(setup(0x21,0xff,0,2)),{})
        self.assertIsNone(d.write);self.assertIsNotNone(d.secondary.write)
        d.transfer(request(4,payload=bytes([4])*256))
        status=d.transfer(request(4,1,length=13))['data']
        self.assertEqual(status,struct.pack('<4sIIB',b'USBS',7,0,0))
        self.assertEqual(d.media,bytes(1024));self.assertEqual(d.secondary.media[512:],bytes([4])*512)
        self.assertEqual(d.control(setup(0xa1,0xfe,0,4,1)),{'data':b'\0'})
        self.assertEqual(d.control(setup(2,1,0,0x84)),{})
        d.control(setup(0,9,0));self.assertEqual(d.transfer(request(4,1,length=13)),{'status':-errno.EPIPE})

    def setUp(self):
        self.device=Composite(bytes(range(256))*8)
        self.assertEqual(self.device.control(setup(0,9,1)),{})

    def output(self, wire):return self.device.transfer(request(2,payload=wire))
    def read(self, length=512):return self.device.transfer(request(2,1,length=length))['data']
    def csw(self, residue=0, status=0, tag=7):
        self.assertEqual(self.read(),struct.pack('<4sIIB',b'USBS',tag,residue,status))

    def test_descriptor_walk_and_disjoint_endpoints(self):
        config=configuration()
        self.assertEqual(struct.unpack('<H',config[2:4])[0],len(config))
        descriptors=[];offset=0
        while offset<len(config):
            size=config[offset];self.assertGreaterEqual(size,2)
            descriptors.append(config[offset:offset+size]);offset+=size
        self.assertEqual(offset,len(config))
        interfaces=[d for d in descriptors if d[1]==4]
        self.assertEqual([(d[2],d[3]) for d in interfaces],[(0,0),(1,0),(1,1),(2,0),(3,0)])
        self.assertEqual([d[2] for d in descriptors if d[1]==5],[1,2,0x82,0x83])
        ac=descriptors[2:6]
        self.assertEqual(sum(map(len,ac)),43)
        self.assertEqual(self.device.control(setup(0x80,6,0x200,length=9)),{'data':config[:9]})
        self.assertEqual(self.device.control(setup(0x81,6,0x2200,3,len(KEYBOARD_REPORT))),{'data':KEYBOARD_REPORT})

    def test_audio_controls_and_invalid_requests(self):
        d=self.device
        self.assertEqual(d.control(setup(0x21,1,0x100,0x200,1),b'\1'),{})
        self.assertEqual(d.control(setup(0xa1,0x81,0x100,0x200,1)),{'data':b'\1'})
        for channel in (1,2):
            self.assertEqual(d.control(setup(0x21,1,0x200+channel,0x200,2),struct.pack('<h',-256*channel)),{})
            self.assertEqual(d.control(setup(0xa1,0x81,0x200+channel,0x200,2)),{'data':struct.pack('<h',-256*channel)})
        for wire,payload in [(setup(0x21,1,0x100,0x200,1),b'\2'),(setup(0x21,1,0x203,0x200,2),bytes(2)),(setup(1,11,2,1),b''),(setup(0x21,1,0x100,0x200,1),b'')]:
            self.assertEqual(d.control(wire,payload),{'status':-errno.EPIPE})

    def test_full_and_split_disk_io_and_flush(self):
        d=self.device;payload=b'x'*512
        self.assertEqual(self.output(cbw(rw(True),512)),{})
        for part in (payload[:17],payload[17:129],payload[129:]):self.assertEqual(self.output(part),{})
        self.csw()
        self.output(cbw(rw(),512,True))
        self.assertEqual(self.read(64)+self.read(448),payload);self.csw()
        self.output(cbw(bytes([0x35])+bytes(9)));self.csw()
        self.assertEqual(d.flushes,1)
        self.output(cbw(bytes([0x25])+bytes(9),8,True))
        self.assertEqual(self.read(),struct.pack('>II',3,512));self.csw()

    def test_audio_disk_hid_interleaving(self):
        d=self.device;d.control(setup(1,11,1,1))
        self.output(cbw(rw(True),512));self.output(b'x'*256)
        for cycle in range(20):
            pcm=bytes([cycle])*384
            urb=request(1,payload=pcm,packets=(IsoPacket(0,192),IsoPacket(192,192)))
            result=d.transfer(urb);wire=completion(urb,**result)
            self.assertEqual(struct.unpack('!i',wire[24:28])[0],384)
            report=bytes([cycle%2,0,4,0,0,0,0,0]);d.keyboard(report)
            self.assertEqual(d.transfer(request(3,1,length=8)),{'data':report})
            self.assertEqual(d.control(setup(0x21,9,0x200,3,1),bytes([cycle%2])),{})
        self.output(b'y'*256);self.csw()
        self.assertEqual(d.media[512:1024],b'x'*256+b'y'*256)
        self.assertEqual(d.audio,b''.join(bytes([c])*384 for c in range(20)))
        self.assertEqual(d.audio_packets,40)
        self.assertIsNone(d.transfer(request(3,1,length=8)))

    def test_reset_aborts_partial_write_and_keeps_other_functions(self):
        d=self.device;original=bytes(d.media)
        d.control(setup(1,11,1,1));d.keyboard(bytes(8))
        self.output(cbw(rw(True),512));self.output(b'x'*256)
        self.assertEqual(d.control(setup(0x21,0xff,0,2)),{})
        self.assertEqual(d.media,original);self.assertEqual(d.alternate,1)
        self.assertEqual(len(d.reports),1);self.assertIsNone(d.write)
        self.output(cbw(rw(),512,True));self.assertEqual(self.read(),original[512:1024]);self.csw()

    def test_bad_cbw_requires_reset_and_cannot_write(self):
        original=bytes(self.device.media)
        for malformed in (b'x',b'USBC'+bytes(27),cbw(rw(True),512)[:13]+b'\1'+cbw(rw(True),512)[14:]):
            self.assertEqual(self.output(malformed),{'status':-errno.EPIPE})
            self.assertEqual(self.output(cbw(rw(True),512)),{'status':-errno.EPIPE})
            self.device.control(setup(0x21,0xff,0,2))
        self.assertEqual(self.device.media,original)

    def test_bounds_phase_error_and_write_overrun(self):
        original=bytes(self.device.media)
        self.output(cbw(rw(True,lba=4),512));self.csw(512,1)
        self.output(cbw(rw(True),512,True));self.csw(512,2)
        self.output(cbw(rw(True),512));self.assertEqual(self.output(bytes(513)),{'status':-errno.EPIPE})
        self.assertEqual(self.device.media,original)

    def test_disable_configuration_and_alternate(self):
        d=self.device;urb=request(1,payload=bytes(192),packets=(IsoPacket(0,192),))
        self.assertEqual(d.transfer(urb),{'status':-errno.EPIPE})
        d.control(setup(1,11,1,1));self.assertEqual(d.transfer(urb),{})
        d.control(setup(1,11,0,1));self.assertEqual(d.transfer(urb),{'status':-errno.EPIPE})
        d.control(setup(0,9,0))
        self.assertEqual(d.transfer(request(2,payload=cbw(bytes(6)))),{'status':-errno.EPIPE})
        self.assertEqual(d.control(setup(1,11,1,1)),{'status':-errno.EPIPE})

    def test_instance_isolation_and_report_limits(self):
        other=Composite(bytes(512));self.device.keyboard(bytes(8))
        self.assertFalse(other.reports)
        for bad in (b'',bytes(9),b'\0\1'+bytes(6)):
            with self.assertRaises(ValueError):self.device.keyboard(bad)
        for _ in range(255):self.device.keyboard(bytes(8))
        with self.assertRaises(ValueError):self.device.keyboard(bytes(8))
        for media in (b'',bytes(513)):
            with self.assertRaises(ValueError):Composite(media)

    def test_pending_hid_cancel_does_not_consume_next_report(self):
        session=Session(self.device)
        self.assertEqual(session.receive(request(3,1,length=8)),[])
        reply=session.receive(Unlink(2,1,1))
        self.assertEqual(struct.unpack('!i',reply[0][20:24])[0],-errno.ECONNRESET)
        self.device.keyboard(bytes([0,0,4,0,0,0,0,0]))
        self.assertEqual(session.poll(),[])
        replies=session.receive(replace(request(3,1,length=8),sequence=3))
        self.assertEqual(replies[0][48:],bytes([0,0,4,0,0,0,0,0]))
        self.assertFalse(session.pending.requests)

    def test_pending_hid_does_not_block_disk_and_audio(self):
        session=Session(self.device)
        self.assertEqual(session.receive(request(3,1,length=8)),[])
        out=replace(request(2,payload=cbw(rw(),512,True)),sequence=2)
        self.assertEqual(len(session.receive(out)),1)
        incoming=replace(request(2,1,length=512),sequence=3)
        self.assertEqual(session.receive(incoming)[0][48:],bytes(self.device.media[512:1024]))
        self.device.control(setup(1,11,1,1))
        audio=replace(request(1,payload=bytes(192),packets=(IsoPacket(0,192),)),sequence=4)
        self.assertEqual(len(session.receive(audio)),1)
        self.assertEqual(list(session.pending.requests),[1])
        self.assertEqual([e['endpoint'] for e in session.events],[2,2,1])
        self.assertEqual([e['order'] for e in session.events],[0,1,2])
        self.assertFalse(session.event_overflow)

    def test_cbw_before_previous_status_is_drained_requires_reset(self):
        self.output(cbw(bytes(6)))
        self.assertEqual(self.output(cbw(bytes(6))),{'status':-errno.EPIPE})
        self.device.control(setup(0x21,0xff,0,2))
        self.output(cbw(bytes(6)));self.csw()

    def test_earlier_pending_bulk_in_completes_when_command_arrives(self):
        session=Session(self.device)
        self.assertEqual(session.receive(request(2,1,length=512)),[])
        replies=session.receive(replace(request(2,payload=cbw(rw(),512,True)),sequence=2))
        self.assertEqual(len(replies),2)
        self.assertEqual(struct.unpack('!I',replies[1][4:8])[0],1)
        self.assertEqual(replies[1][48:],self.device.media[512:1024])
        self.assertFalse(session.pending.requests)

    def test_audio_capacity_and_bad_packet_leave_capture_unchanged(self):
        d=self.device;d.control(setup(1,11,1,1))
        urb=request(1,payload=bytes(192),packets=(IsoPacket(0,192),))
        with patch('usbip_composite.MAX_AUDIO_BYTES',192):
            self.assertEqual(d.transfer(urb),{})
            self.assertEqual(d.transfer(urb),{'status':-errno.ENOSPC})
        bad=request(1,payload=bytes(3),packets=(IsoPacket(0,3),))
        self.assertEqual(d.transfer(bad),{'status':-errno.EINVAL})
        self.assertEqual(len(d.audio),192);self.assertEqual(d.audio_packets,1)

    def test_guest_read_write16_mode_and_sense_contract(self):
        cdb=bytes([0x8a,0])+struct.pack('>Q',2)+struct.pack('>I',1)+bytes(2)
        self.output(cbw(cdb,512));self.output(b'z'*512);self.csw()
        self.output(cbw(bytes([0x88])+cdb[1:],512,True))
        self.assertEqual(self.read(),b'z'*512);self.csw()
        self.output(cbw(bytes([0x1a,8,0x3f,0,4,0]),4,True))
        self.assertEqual(self.read(),bytes([3,0,0,0]));self.csw()
        self.output(cbw(bytes([0xff])+bytes(5),64,True))
        self.assertEqual(self.read(),b'');self.csw(64,1)
        self.output(cbw(bytes([3,0,0,0,252,0]),252,True))
        sense=self.read();self.assertEqual((sense[2],sense[12],sense[13]),(5,0x20,0))
        self.csw(234)


if __name__=='__main__':unittest.main()

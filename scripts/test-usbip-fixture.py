import errno
import io
import socket
import struct
import unittest
import usbip_fixture as u


class Reader:
    def __init__(self, data, chunk=999999):
        self.data = io.BytesIO(data)
        self.chunk = chunk
    def recv(self, size):
        return self.data.read(min(size, self.chunk))


def submit(sequence=7, direction=0, endpoint=1, payload=b'abcdefgh', packets=(), length=None):
    length = len(payload) if length is None else length
    header = struct.pack('!5IIiiii8s', 1, sequence, 1, direction, endpoint, 0,
                         length, -1, len(packets), 1, bytes(8))
    return header+(payload if direction == 0 else b'')+b''.join(struct.pack('!4I', offset, size, 0, 0) for offset, size in packets)


class Protocol(unittest.TestCase):
    def test_fragmentation_and_every_truncated_prefix(self):
        wire = submit(packets=((0,3),(4,4)))
        expected = u.read_request(Reader(wire))
        for chunk in range(1,len(wire)+1):
            self.assertEqual(u.read_request(Reader(wire,chunk)),expected)
        for end in range(1,len(wire)):
            with self.assertRaises(EOFError):u.read_request(Reader(wire[:end]))
        self.assertIsNone(u.read_request(Reader(b'')))

    def test_real_socket_stream_keeps_message_boundaries(self):
        left,right=socket.socketpair()
        try:
            left.sendall(submit(sequence=1)+submit(sequence=2,direction=1,length=64))
            self.assertEqual(u.read_request(right).payload,b'abcdefgh')
            request=u.read_request(right)
            self.assertEqual((request.sequence,request.length,request.payload),(2,64,b''))
            left.shutdown(socket.SHUT_WR)
            self.assertIsNone(u.read_request(right))
        finally:left.close();right.close()

    def test_limits_reject_before_reading_payload(self):
        wire=submit()
        for offset,value in [(0,3),(12,2),(16,16),(24,-1),(24,u.MAX_TRANSFER+1),(32,-2),(32,u.MAX_PACKETS+1)]:
            bad=bytearray(wire[:48]);struct.pack_into('!I',bad,offset,value&0xffffffff)
            with self.subTest(offset=offset,value=value),self.assertRaises(ValueError):u.read_request(Reader(bad))
        with self.assertRaises(ValueError):u.read_request(Reader(submit(endpoint=0,packets=((0,8),))))

    def test_iso_ranges_and_untrusted_result_fields(self):
        for packets in (((0,9),),((4,4),(0,4)),((0,6),(4,4))):
            with self.assertRaises(ValueError):u.read_request(Reader(submit(packets=packets)))
        for offset in (64,68):
            wire=bytearray(submit(packets=((0,8),)));struct.pack_into('!I',wire,offset,1)
            with self.assertRaises(ValueError):u.read_request(Reader(wire))

    def test_iso_out_completion_has_packet_actuals_not_payload(self):
        request=u.read_request(Reader(submit(packets=((0,4),(4,4)))))
        reply=u.completion(request,packets=[(4,0),(2,-errno.EXDEV)])
        self.assertEqual(len(reply),80)
        self.assertEqual(struct.unpack('!5Iiiiii8x',reply[:48]),(3,7,0,0,0,0,6,-1,2,1))
        self.assertEqual(struct.unpack('!IIIi',reply[64:]),(4,4,2,-errno.EXDEV))

    def test_linux_usbfs_unexecuted_packet_status(self):
        wire=bytearray(submit(packets=((0,8),)))
        struct.pack_into('!i',wire,68,-errno.EXDEV)
        request=u.read_request(Reader(wire,1))
        self.assertEqual(request.packets,(u.IsoPacket(0,8),))
        self.assertEqual(struct.unpack('!IIIi',u.completion(request)[48:]),(0,8,8,0))
        struct.pack_into('!i',wire,68,-errno.EPIPE)
        with self.assertRaises(ValueError):u.read_request(Reader(wire))

    def test_iso_in_returns_packed_short_data_and_original_offsets(self):
        request=u.read_request(Reader(submit(direction=1,length=16,packets=((0,4),(8,8)))))
        reply=u.completion(request,data=b'abcdef',packets=[(2,0),(4,0)])
        self.assertEqual(reply[48:54],b'abcdef')
        self.assertEqual(struct.unpack('!IIIi',reply[70:]),(8,8,4,0))
        for result in ({'data':b'x','packets':[(2,0),(4,0)]},{'data':b'abcdef','actual':7,'packets':[(2,0),(4,0)]},{'packets':[(5,0),(0,0)]}):
            with self.assertRaises(ValueError):u.completion(request,**result)

    def test_noniso_in_short_and_out_error(self):
        request=u.read_request(Reader(submit(direction=1,length=64)))
        reply=u.completion(request,data=b'xyz')
        self.assertEqual(struct.unpack('!i',reply[24:28])[0],3)
        self.assertEqual(reply[48:],b'xyz')
        out=u.read_request(Reader(submit()))
        self.assertEqual(struct.unpack('!i',u.completion(out,status=-errno.EPIPE)[24:28])[0],0)
        for options in ({'data':b'x'},{'actual':9},{'status':1},{'packets':[]}):
            with self.assertRaises(ValueError):u.completion(out,**options)

    def test_unlink_wins_and_late_completion_cannot_escape(self):
        pending=u.Pending();request=u.read_request(Reader(submit()))
        pending.accept(request)
        unlink=struct.pack('!6I24x',2,8,1,0,0,7)
        reply=pending.accept(u.read_request(Reader(unlink)))
        self.assertEqual(struct.unpack('!i',reply[20:24])[0],-errno.ECONNRESET)
        with self.assertRaises(KeyError):pending.finish(7)
        self.assertEqual(struct.unpack('!i',pending.accept(u.read_request(Reader(unlink)))[20:24])[0],0)

    def test_completion_wins_and_invalid_reply_retains_ownership(self):
        pending=u.Pending();pending.accept(u.read_request(Reader(submit())))
        with self.assertRaises(ValueError):pending.finish(7,actual=99)
        self.assertIn(7,pending.requests)
        pending.finish(7)
        self.assertEqual(struct.unpack('!i',pending.accept(u.Unlink(8,1,7))[20:24])[0],0)
        with self.assertRaises(KeyError):pending.finish(7)

    def test_identity_capacity_duplicates_and_unlink_collision(self):
        pending=u.Pending()
        for n in range(u.MAX_PENDING):pending.accept(u.read_request(Reader(submit(sequence=n))))
        with self.assertRaises(ValueError):pending.accept(u.read_request(Reader(submit(sequence=999))))
        with self.assertRaises(ValueError):pending.accept(u.read_request(Reader(submit(sequence=1))))
        with self.assertRaises(ValueError):pending.accept(u.Unlink(999,2,0))
        with self.assertRaises(ValueError):pending.accept(u.Unlink(1,1,0))
        self.assertEqual(len(pending.requests),u.MAX_PENDING)


if __name__=='__main__':unittest.main()

"""Bounded USB/IP URB transport for the local native USB device fixture.

Wire contract: https://docs.kernel.org/usb/usbip_protocol.html. Discovery/import
is unnecessary for a private socket pair handed directly to Linux VHCI.
"""
from dataclasses import dataclass
import errno
import struct

MAX_TRANSFER = 1024 * 1024
MAX_PACKETS = 1024
MAX_PENDING = 256


def receive_exact(sock, size, eof=False):
    data = bytearray()
    while len(data) < size:
        part = sock.recv(size-len(data))
        if not part:
            if eof and not data:
                return None
            raise EOFError('Truncated USB/IP message')
        data.extend(part)
    return bytes(data)


@dataclass(frozen=True)
class IsoPacket:
    offset: int
    length: int


@dataclass(frozen=True)
class Submit:
    sequence: int
    device: int
    direction: int
    endpoint: int
    flags: int
    length: int
    frame: int
    interval: int
    setup: bytes
    payload: bytes
    packets: tuple
    packet_count: int


@dataclass(frozen=True)
class Unlink:
    sequence: int
    device: int
    target: int


def read_request(sock):
    header = receive_exact(sock, 48, eof=True)
    if header is None:
        return None
    command, sequence, device, direction, endpoint = struct.unpack('!5I', header[:20])
    if direction not in (0, 1) or endpoint > 15:
        raise ValueError('Invalid USB/IP endpoint/direction')
    if command == 2:
        if endpoint or any(header[24:]):
            raise ValueError('Invalid USB/IP unlink padding/endpoint')
        return Unlink(sequence, device, struct.unpack('!I', header[20:24])[0])
    if command != 1:
        raise ValueError('Unsupported USB/IP command')
    flags, length, frame, count, interval = struct.unpack('!Iiiii', header[20:40])
    if not 0 <= length <= MAX_TRANSFER or not -1 <= count <= MAX_PACKETS:
        raise ValueError('USB/IP transfer exceeds fixture limits')
    if count > 0 and endpoint == 0:
        raise ValueError('Control endpoint cannot carry ISO packets')
    payload = receive_exact(sock, length) if direction == 0 else b''
    packets = []
    end = 0
    for _ in range(max(count, 0)):
        offset, size, actual, status = struct.unpack('!IIIi', receive_exact(sock, 16))
        # usbfs initializes unexecuted ISO packets to -EXDEV.
        if offset < end or offset+size > length or actual or status not in (0, -errno.EXDEV):
            raise ValueError(f'Invalid USB/IP ISO packet range/result: offset={offset} length={size} actual={actual} status={status}')
        packets.append(IsoPacket(offset, size))
        end = offset+size
    return Submit(sequence, device, direction, endpoint, flags, length, frame,
                  interval, header[40:], payload, tuple(packets), count)


def completion(request, data=b'', status=0, actual=None, packets=None):
    if status > 0 or status < -4095:
        raise ValueError('Invalid completion status')
    if request.direction == 0 and data:
        raise ValueError('OUT completion cannot contain payload')
    iso = b''
    errors = 0
    if request.packets:
        if packets is None:
            packets = [(p.length if status == 0 else 0, status) for p in request.packets]
        if len(packets) != len(request.packets):
            raise ValueError('ISO completion count mismatch')
        total = 0
        for packet, (size, error) in zip(request.packets, packets):
            if not 0 <= size <= packet.length or not -4095 <= error <= 0:
                raise ValueError('Invalid ISO packet completion')
            total += size
            errors += error != 0
            iso += struct.pack('!IIIi', packet.offset, packet.length, size, error)
        if actual is not None and actual != total:
            raise ValueError('ISO actual length mismatch')
        actual = total
    elif packets is not None:
        raise ValueError('Non-ISO transfer has packet completions')
    if actual is None:
        actual = len(data) if request.direction else (request.length if status == 0 else 0)
    if not 0 <= actual <= request.length or (request.direction and len(data) != actual):
        raise ValueError('Invalid USB/IP actual length')
    return (struct.pack('!5Iiiiii8x', 3, request.sequence, 0, 0, 0, status,
                        actual, request.frame, request.packet_count, errors)
            + data + iso)


class Pending:
    """Single-owner lifecycle: one terminal reply per accepted submission."""
    def __init__(self, device=1):
        self.device = device
        self.requests = {}

    def accept(self, request):
        if request.device != self.device:
            raise ValueError('Foreign USB/IP device')
        if isinstance(request, Unlink):
            if request.sequence in self.requests:
                raise ValueError('Unlink sequence collides with pending request')
            removed = self.requests.pop(request.target, None)
            return struct.pack('!5Ii24x', 4, request.sequence, 0, 0, 0,
                               -errno.ECONNRESET if removed is not None else 0)
        if request.sequence in self.requests or len(self.requests) >= MAX_PENDING:
            raise ValueError('Duplicate or excessive pending USB/IP requests')
        self.requests[request.sequence] = request
        return None

    def finish(self, sequence, **result):
        request = self.requests[sequence]
        reply = completion(request, **result)
        del self.requests[sequence]
        return reply


def native_probe(binary, directory):
    """Qualify the URB codec against Linux VHCI, without QEMU or guest claims."""
    import json
    import os
    from pathlib import Path
    import socket
    import subprocess
    import threading
    import time
    from usb_gadget import free_port
    subprocess.run(['modprobe','vhci_hcd'],check=True)
    host=Path('/sys/devices/platform/vhci_hcd.0')
    port=free_port((host/'status').read_text())
    server,client=socket.socketpair()
    serial='aluminos-usbip-'+str(os.getpid())
    device=bytes.fromhex('12010002000000406b1d0501000101020301')
    config=bytes([9,2,27,0,1,1,0,0x80,50,9,4,0,0,1,0xff,0,0,0,9,5,1,0x0d,192,0,1,0,0])
    pending=Pending();failures=[];records=[]
    def handler():
        try:
            while (request:=read_request(server)) is not None:
                reply=pending.accept(request)
                if reply is not None:
                    records.append({'unlink':request.target})
                    server.sendall(reply);continue
                if request.endpoint==0:
                    kind,command,value,index,length=struct.unpack('<BBHHH',request.setup)
                    payload=b'';status=0
                    if (kind,command)==(0x80,6):
                        if value>>8==1:payload=device
                        elif value>>8==2:payload=config
                        elif value>>8==3:
                            number=value&255
                            if number==0:payload=bytes([4,3,9,4])
                            elif number in (1,2,3):
                                text={1:'AluminOS',2:'ISO transport fixture',3:serial}[number].encode('utf-16le')
                                payload=bytes([len(text)+2,3])+text
                            else:status=-errno.EPIPE
                        else:status=-errno.EPIPE
                    elif (kind,command)==(0,9):
                        if value not in (0,1):status=-errno.EPIPE
                    elif command==0 and kind in (0x80,0x81,0x82):payload=bytes(2)
                    elif (kind,command)==(0x80,8):payload=b'\x01'
                    elif (kind,command)==(0x81,10):payload=b'\x00'
                    elif (kind,command)==(1,11) and value==0:pass
                    else:status=-errno.EPIPE
                    server.sendall(pending.finish(request.sequence,data=payload[:length],status=status))
                elif request.endpoint==1 and request.direction==0 and len(request.packets)==2:
                    cycle=request.payload[0]
                    expected=bytes([cycle])+bytes((n*7+cycle)%256 for n in range(1,384))
                    if request.payload!=expected or request.packets!=(IsoPacket(0,192),IsoPacket(192,192)):
                        raise ValueError('Native ISO payload/packet ranges differ')
                    records.append({'iso':cycle,'bytes':len(request.payload),'packets':2})
                    if cycle==2:continue
                    if cycle not in (0,1):raise ValueError('Unexpected ISO test cycle')
                    result=[(192,0),(192,0)] if cycle==0 else [(192,0),(128,-errno.EXDEV)]
                    server.sendall(pending.finish(request.sequence,packets=result))
                else:
                    server.sendall(pending.finish(request.sequence,status=-errno.EPIPE))
        except (OSError,EOFError) as error:
            if not closing.is_set():failures.append(repr(error))
        except BaseException as error:failures.append(repr(error))
        finally:
            # A rejected wire request must also wake usbfs waiters. Otherwise
            # process exit can block in close() while VHCI owns its URBs.
            try:server.shutdown(socket.SHUT_RDWR)
            except OSError:pass
    closing=threading.Event();worker=threading.Thread(target=handler)
    worker.start();attached=False
    try:
        # Linux enum usb_device_speed: FULL=2 (LOW=1 cannot carry ISO).
        (host/'attach').write_text(f'{port} {client.fileno()} 1 2\n')
        attached=True
        deadline=time.monotonic()+10;node=None
        while time.monotonic()<deadline:
            if failures:raise RuntimeError(failures)
            for path in Path('/sys/bus/usb/devices').glob('*'):
                try:
                    if (path/'serial').read_text().strip()==serial:
                        bus=int((path/'busnum').read_text());address=int((path/'devnum').read_text())
                        if (path/'bConfigurationValue').read_text().strip()=='1':node=f'/dev/bus/usb/{bus:03}/{address:03}';break
                except FileNotFoundError:pass
            if node:break
            time.sleep(.02)
        if node is None:raise TimeoutError('Userspace USB/IP device did not enumerate')
        subprocess.run([str(binary),node],check=True,timeout=15)
        if failures:raise RuntimeError(failures)
        if [r['iso'] for r in records if 'iso' in r]!=[0,1,2] or len([r for r in records if 'unlink' in r])!=1:
            raise RuntimeError('Missing native ISO or cancellation transcript')
    finally:
        closing.set()
        if attached:
            try:(host/'detach').write_text(str(port)+'\n')
            except OSError as error:
                if error.errno != errno.EINVAL:failures.append(repr(error))
        for endpoint in (client,server):
            try:endpoint.shutdown(socket.SHUT_RDWR)
            except OSError:pass
            endpoint.close()
        worker.join(timeout=5)
        directory.mkdir(parents=True,exist_ok=True)
        (directory/'usbip-native.json').write_text(json.dumps({'records':records,'errors':failures,'worker_joined':not worker.is_alive()},indent=2)+'\n')
        if worker.is_alive():raise RuntimeError('USB/IP worker did not join')
    print('Native USB/IP ISO transport verified; guest audio remains unqualified')


if __name__=='__main__':
    from pathlib import Path
    import sys
    import time
    if len(sys.argv)!=2:raise SystemExit('usage: usbip_fixture.py <native-probe-binary>')
    root=Path(__file__).resolve().parents[1]
    native_probe(Path(sys.argv[1]).resolve(),root/'target/usbip-fixture'/str(time.time_ns()))

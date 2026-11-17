"""Deterministic full-speed audio/BOT/boot-keyboard USB device for USB/IP.

This is a test peripheral, not a production host driver. Each instance owns its
media, control state and endpoint state; the transport owns pending URBs.
"""
import errno
import struct
import time
from dataclasses import replace
from collections import deque
from usb_gadget import KEYBOARD_REPORT
from usbip_fixture import Pending

MAX_AUDIO_BYTES = 64 * 1024 * 1024


def configuration(second=False):
    # Interfaces 0/1: UAC1, 2: BOT, 3: boot keyboard. Endpoint addresses
    # are distinct across all functions, including inactive alternates.
    b = bytearray([9,2,0,0,4,1,0,0x80,50,9,4,0,0,0,1,1,0,0])
    b.extend([9,0x24,1,0,1,43,0,1,1])
    b.extend([12,0x24,2,5,1,1,0,2,3,0,0,0])
    b.extend([13,0x24,6,2,5,2,1,0,2,0,2,0,0])
    b.extend([9,0x24,3,9,1,3,0,2,0])
    b.extend([9,4,1,0,0,1,2,0,0,9,4,1,1,1,1,2,0,0])
    b.extend([7,0x24,1,5,0,1,0,11,0x24,2,1,2,2,16,1,0x80,0xbb,0])
    b.extend([9,5,1,0x0d,192,0,1,0,0,7,0x25,1,0,0,0,0])
    b.extend([9,4,2,0,2,8,6,0x50,0,7,5,2,2,64,0,0,7,5,0x82,2,64,0,0])
    b.extend([9,4,3,0,1,3,1,1,0])
    b.extend([9,0x21,0x11,1,0,1,0x22,len(KEYBOARD_REPORT),0,7,5,0x83,3,8,0,10])
    if second:
        b[4]+=1
        b.extend([9,4,4,0,2,8,6,0x50,0,7,5,4,2,64,0,0,7,5,0x84,2,64,0,0])
    struct.pack_into('<H',b,2,len(b))
    return bytes(b)


class Composite:
    def __init__(self, media, serial='aluminos-composite-iso', second_media=None):
        if not media or len(media)%512:
            raise ValueError('Media must contain complete 512-byte blocks')
        self.media = bytearray(media)
        self.serial = serial
        self.secondary=Composite(second_media,serial+'-disk2') if second_media is not None else None
        self.config = configuration(self.secondary is not None)
        self.configured = 0
        self.alternate = 0
        self.mute = 0
        self.volumes = [0,0,0]
        self.leds = 0
        self.idle = 0
        self.protocol = 1
        self.reports = deque()
        self.audio = bytearray()
        self.audio_packets = 0
        self.flushes = 0
        self.sense = (0,0,0)
        self.reset_bulk()

    def reset_bulk(self):
        self.bulk_in = deque()
        self.write = None
        self.halted = False

    def control(self, setup, payload=b''):
        kind,command,value,index,length = struct.unpack('<BBHHH',setup)
        if self.secondary is not None and kind&31==1 and index==4:
            return self.secondary.control(struct.pack('<BBHHH',kind,command,value,2,length),payload)
        if self.secondary is not None and kind&31==2 and index in (4,0x84):
            return self.secondary.control(struct.pack('<BBHHH',kind,command,value,index-2,length),payload)
        incoming = bool(kind&0x80)
        if (incoming and payload) or (not incoming and len(payload)!=length):
            return {'status':-errno.EPIPE}
        result = None
        if (kind,command)==(0x80,6):
            number=value&255
            if value>>8==1 and number==0:
                result=bytes.fromhex('12010002000000406b1d0601000101020301')
            elif value>>8==2 and number==0:result=self.config
            elif value>>8==3:
                if number==0:result=bytes([4,3,9,4])
                elif number in (1,2,3):
                    text={1:'AluminOS',2:'Audio storage keyboard fixture',3:self.serial}[number].encode('utf-16le')
                    if len(text)>252:raise ValueError('Serial string too long')
                    result=bytes([len(text)+2,3])+text
        elif (kind,command,value,index,length)==(0x81,6,0x2200,3,len(KEYBOARD_REPORT)):
            result=KEYBOARD_REPORT
        elif (kind,command)==(0,9) and value in (0,1) and index==0 and length==0:
            self.configured=value;self.alternate=0;self.reset_bulk();self.reports.clear();result=b''
            if self.secondary is not None:self.secondary.control(setup,payload)
        elif (kind,command,value,index)==(0x80,8,0,0):result=bytes([self.configured])
        elif command==0 and kind in (0x80,0x81,0x82) and value==0:
            if kind==0x80 and index==0 or kind==0x81 and index<4 or kind==0x82 and index in (0,1,2,0x82,0x83):result=bytes(2)
        elif self.configured:
            if (kind,command)==(1,11) and length==0 and index<4 and (value==0 or index==1 and value==1):
                if index==1:self.alternate=value
                result=b''
            elif (kind,command,value)==(0x81,10,0) and index<4:result=bytes([self.alternate if index==1 else 0])
            elif (kind,command,value,index,length)==(0xa1,0xfe,0,2,1):result=b'\0'
            elif (kind,command,value,index,length)==(0x21,0xff,0,2,0):self.reset_bulk();result=b''
            elif (kind,command,value,length)==(2,1,0,0) and index in (2,0x82):result=b''
            elif index==3:
                if (kind,command,value,length)==(0x21,9,0x200,1):self.leds=payload[0];result=b''
                elif (kind,command)==(0x21,10) and value&255==0 and length==0:self.idle=value>>8;result=b''
                elif (kind,command)==(0x21,11) and value in (0,1) and length==0:self.protocol=value;result=b''
                elif (kind,command,value)==(0xa1,2,0):result=bytes([self.idle])
                elif (kind,command,value)==(0xa1,3,0):result=bytes([self.protocol])
            elif index==0x200:
                channel=value&255;selector=value>>8
                if selector==1 and channel==0:
                    if (kind,command,length)==(0x21,1,1) and payload[0] in (0,1):self.mute=payload[0];result=b''
                    elif (kind,command)==(0xa1,0x81):result=bytes([self.mute])
                elif selector==2 and channel in (1,2):
                    if (kind,command,length)==(0x21,1,2):self.volumes[channel]=struct.unpack('<h',payload)[0];result=b''
                    elif kind==0xa1 and command in (0x81,0x82,0x83,0x84):
                        result=struct.pack('<h',{0x81:self.volumes[channel],0x82:-32768,0x83:0,0x84:256}[command])
        if result is None:return {'status':-errno.EPIPE}
        return {'data':result[:length]} if incoming else {}

    def keyboard(self, report):
        if len(report)!=8 or report[1] or len(self.reports)>=256:
            raise ValueError('Invalid or excessive keyboard reports')
        self.reports.append(bytes(report))

    def transfer(self, request):
        if request.endpoint==0:return self.control(request.setup,request.payload)
        if not self.configured:return {'status':-errno.EPIPE}
        if request.endpoint==4 and self.secondary is not None:
            return self.secondary.transfer(replace(request,endpoint=2))
        if request.endpoint==1 and request.direction==0 and request.packets and self.alternate==1:
            if any(p.length>192 or p.length%4 for p in request.packets):return {'status':-errno.EINVAL}
            if len(self.audio)+sum(p.length for p in request.packets)>MAX_AUDIO_BYTES:
                return {'status':-errno.ENOSPC}
            for packet in request.packets:
                self.audio.extend(request.payload[packet.offset:packet.offset+packet.length])
            self.audio_packets+=len(request.packets)
            return {}
        if request.endpoint==3 and request.direction==1 and not request.packets:
            if request.length<8:return {'status':-errno.EPIPE}
            return {'data':self.reports.popleft()} if self.reports else None
        if request.endpoint==2 and not request.packets:
            if self.halted:return {'status':-errno.EPIPE}
            if request.direction:
                if not self.bulk_in:return None
                data=self.bulk_in.popleft();part=data[:request.length]
                if len(part)<len(data):self.bulk_in.appendleft(data[len(part):])
                return {'data':part}
            return self.bulk_out(request.payload)
        return {'status':-errno.EPIPE}

    def csw(self, tag, residue, status):
        self.bulk_in.append(struct.pack('<4sIIB',b'USBS',tag,residue,status))

    def bulk_out(self, data):
        if self.write is not None:
            tag,start,total,buffer=self.write
            if len(buffer)+len(data)>total:self.halted=True;return {'status':-errno.EPIPE}
            buffer.extend(data)
            if len(buffer)==total:
                self.media[start:start+total]=buffer;self.write=None;self.csw(tag,0,0)
            return {}
        if self.bulk_in:
            self.halted=True
            return {'status':-errno.EPIPE}
        if len(data)!=31 or data[:4]!=b'USBC':self.halted=True;return {'status':-errno.EPIPE}
        _,tag,length,flags,lun,size,cdb=struct.unpack('<4sIIBBB16s',data)
        if flags not in (0,0x80) or lun!=0 or not 1<=size<=16:
            self.halted=True;return {'status':-errno.EPIPE}
        op=cdb[0];reply=None;expected=0;direction=0x80
        if op==0x12 and size==6:
            reply=bytes([0,0x80,5,2,31,0,0,0])+b'AluminOS'+b'USB test disk   '+b'0001';reply=reply[:cdb[4]]
        elif op==0x03 and size==6:
            key,asc,ascq=self.sense
            reply=(bytes([0x70,0,key,0,0,0,0,10,0,0,0,0,asc,ascq,0,0,0,0]))[:cdb[4]]
            self.sense=(0,0,0)
        elif op==0x1a and size==6:reply=bytes([3,0,0,0])[:cdb[4]]
        elif op==0x25 and size==10:reply=struct.pack('>II',len(self.media)//512-1,512)
        elif op in (0x28,0x2a,0x88,0x8a) and size==(10 if op in (0x28,0x2a) else 16):
            if size==10:
                start=struct.unpack('>I',cdb[2:6])[0]*512;expected=struct.unpack('>H',cdb[7:9])[0]*512
            else:
                start=struct.unpack('>Q',cdb[2:10])[0]*512;expected=struct.unpack('>I',cdb[10:14])[0]*512
            if start+expected>len(self.media):
                self.sense=(5,0x21,0)
                if length and flags==0x80:self.bulk_in.append(b'')
                self.csw(tag,length,1);return {}
            if op in (0x28,0x88):reply=bytes(self.media[start:start+expected])
            else:direction=0
        elif op in (0,0x1b,0x1e,0x35):reply=b'';direction=0
        else:
            self.sense=(5,0x20,0)
            if length and flags==0x80:self.bulk_in.append(b'')
            self.csw(tag,length,1);return {}
        if reply is not None:expected=len(reply)
        if (length<expected or direction==0 and length!=expected) or (length and flags!=direction):self.csw(tag,length,2);return {}
        if op in (0x2a,0x8a) and expected:self.write=(tag,start,expected,bytearray());return {}
        if reply or length and direction==0x80:self.bulk_in.append(reply)
        if op==0x35:self.flushes+=1
        self.csw(tag,length-expected,0);return {}


class Session:
    """Serialize device effects and URB ownership on the transport worker.

    Empty HID/bulk IN requests remain pending. New host requests or explicitly
    queued input can make them ready; cancellation removes them before polling.
    """
    def __init__(self, device):
        self.device = device
        self.pending = Pending()
        self.events=[]
        self.event_overflow=False

    def receive(self, request):
        reply = self.pending.accept(request)
        if reply is not None:return [reply]
        return self.poll()

    def poll(self):
        replies=[]
        while True:
            completed=0
            for sequence,request in list(self.pending.requests.items()):
                result=self.device.transfer(request)
                if result is not None:
                    if request.endpoint and result.get('status',0)==0:
                        if len(self.events)>=65536:self.event_overflow=True
                        else:
                            payload=result.get('data',request.payload)
                            self.events.append(dict(order=len(self.events),time_ns=time.monotonic_ns(),
                                endpoint=request.endpoint,direction=request.direction,
                                bytes=len(payload),nonzero=any(payload),audio_packets=self.device.audio_packets))
                    replies.append(self.pending.finish(sequence,**result))
                    completed+=1
            if not completed:break
        return replies

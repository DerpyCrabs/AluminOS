"""Private VHCI transport for the audio/storage/HID test peripheral."""
import errno
import hashlib
import json
import os
from pathlib import Path
import signal
import socket
import subprocess
import sys
import threading
import time
from usb_gadget import free_port
from usbip_composite import Composite, Session
from usbip_fixture import read_request


class Worker:
    def __init__(self, media, directory, second=False, audio=None):
        self.audio=audio
        self.directory=Path(directory)
        self.device=Composite(media,'aluminos-usbip-composite-'+str(os.getpid()),media if second else None)
        self.interface_count=5 if second else 4
        self.session=Session(self.device)
        self.host=Path('/sys/devices/platform/vhci_hcd.0')
        self.port=None
        self.server,self.client=socket.socketpair()
        self.lock=threading.Lock()
        self.closing=threading.Event()
        self.errors=[]
        self.requests=0
        self.thread=threading.Thread(target=self.run,name='usbip-peripheral')
        self.thread.start()

    def send(self, replies):
        for reply in replies:self.server.sendall(reply)

    def run(self):
        try:
            while (request:=read_request(self.server)) is not None:
                with self.lock:
                    self.requests+=1
                    before=len(self.device.audio)
                    replies=self.session.receive(request)
                    if self.audio is not None:
                        self.audio.feed(bytes(self.device.audio[before:]))
                        if not self.device.alternate:self.audio.end()
                    self.send(replies)
        except (OSError,EOFError) as error:
            if not self.closing.is_set():self.errors.append(repr(error))
        except Exception as error:self.errors.append(repr(error))
        finally:
            try:self.server.shutdown(socket.SHUT_RDWR)
            except OSError:pass

    def attach(self):
        subprocess.run(['modprobe','vhci_hcd'],check=True)
        port=free_port((self.host/'status').read_text())
        (self.host/'attach').write_text(f'{port} {self.client.fileno()} 1 2\n')
        self.port=port
        deadline=time.monotonic()+15
        while time.monotonic()<deadline:
            if self.errors:raise RuntimeError(self.errors)
            for path in Path('/sys/bus/usb/devices').glob('*'):
                try:
                    if (path/'serial').read_text().strip()!=self.device.serial:continue
                    if (path/'bConfigurationValue').read_text().strip()!='1':continue
                    interfaces=list(path.glob(path.name+':*'))
                    if len(interfaces)!=self.interface_count:continue
                    self.path=path
                    bus=int((path/'busnum').read_text());address=int((path/'devnum').read_text())
                    self.node=Path(f'/dev/bus/usb/{bus:03}/{address:03}')
                    return dict(bus=bus,address=address,serial=self.device.serial)
                except FileNotFoundError:pass
            time.sleep(.02)
        raise TimeoutError('Composite USB/IP peripheral did not enumerate four interfaces')

    def keyboard(self, report):
        interfaces=list(self.path.glob(self.path.name+':*'))
        if len(interfaces)!=self.interface_count or any(not (i/'driver').is_symlink() or (i/'driver').resolve().name!='usbfs' for i in interfaces):
            raise RuntimeError('Input requires all four interfaces claimed by usbfs')
        with self.lock:
            self.device.keyboard(bytes(report));self.send(self.session.poll())

    def state(self):
        with self.lock:
            return dict(leds=self.device.leds,audio_bytes=len(self.device.audio),
                        audio_packets=self.device.audio_packets,flushes=self.device.flushes,
                        pending=len(self.session.pending.requests),requests=self.requests,
                        errors=list(self.errors),media_sha256=hashlib.sha256(self.device.media).hexdigest(),
                        secondary_sha256=hashlib.sha256(self.device.secondary.media).hexdigest() if self.device.secondary else None)

    def close(self):
        self.closing.set()
        if self.port is not None:
            try:(self.host/'detach').write_text(str(self.port)+'\n')
            except OSError as error:
                if error.errno!=errno.EINVAL:self.errors.append(repr(error))
            self.port=None
        for endpoint in (self.client,self.server):
            try:endpoint.shutdown(socket.SHUT_RDWR)
            except OSError:pass
        self.thread.join(5)
        for endpoint in (self.client,self.server):endpoint.close()
        if self.audio is not None:self.audio.close()
        self.directory.mkdir(parents=True,exist_ok=True)
        # Preserve a partial capture on failure, without committing a partial
        # BOT write. These are diagnostic artifacts, never a production disk.
        (self.directory/'disk.raw').write_bytes(self.device.media)
        if self.device.secondary:(self.directory/'disk2.raw').write_bytes(self.device.secondary.media)
        (self.directory/'audio.s16le').write_bytes(self.device.audio)
        (self.directory/'transfers.json').write_text(json.dumps({'events':self.session.events,'overflow':self.session.event_overflow})+'\n')
        state=dict(leds=self.device.leds,audio_bytes=len(self.device.audio),
                   audio_packets=self.device.audio_packets,flushes=self.device.flushes,
                   pending=len(self.session.pending.requests),requests=self.requests,
                   errors=self.errors,worker_joined=not self.thread.is_alive())
        (self.directory/'result.json').write_text(json.dumps(state,indent=2)+'\n')
        if self.thread.is_alive():raise RuntimeError('Composite worker failed to join')


def main():
    def terminate(_signum,_frame):raise SystemExit('Fixture terminated')
    signal.signal(signal.SIGTERM,terminate)
    root=Path(__file__).resolve().parents[1]
    directory=root/'target/usbip-composite'/str(time.time_ns())
    from usb_input import storage_fixture
    second=sys.argv[1:2]==['--serve'] and sys.argv[3:]==['--two-disks']
    audio=None
    if sys.argv[1:2]==['--serve']:
        from usb_audio_sink import LiveAudio
        audio=LiveAudio(directory/'clock',int(sys.argv[2]))
    worker=Worker(storage_fixture(),directory,second,audio)
    try:
        identity=worker.attach()
        if sys.argv[1:2]==['--probe']:
            if len(sys.argv)==3:
                subprocess.run([str(Path(sys.argv[2]).resolve()),str(worker.node)],check=True,timeout=15)
                with worker.lock:
                    expected_audio=bytes((n*13+7)%256 for n in range(8*192))
                    expected_disk=bytes((n*3+11)%256 for n in range(512))
                    if worker.device.audio!=expected_audio or worker.device.audio_packets!=8:
                        raise RuntimeError('Native composite audio payload mismatch')
                    if worker.device.media[7*512:8*512]!=expected_disk or worker.device.leds!=2:
                        raise RuntimeError('Native composite storage/LED state mismatch')
            print(json.dumps(dict(identity=identity,state=worker.state(),artifacts=str(directory))),flush=True)
        elif (len(sys.argv)==3 or second) and sys.argv[1]=='--serve':
            uid=int(sys.argv[2]);os.chown(worker.node,uid,-1);os.chmod(worker.node,0o600)
            print(json.dumps(dict(**identity,artifacts=str(directory))),flush=True)
            for line in sys.stdin:
                message=json.loads(line)
                if message['command']=='close':break
                if message['command']=='write':
                    if message.get('interface')!=3:raise ValueError('Keyboard interface must be 3')
                    worker.keyboard(message['report']);result={'written':True}
                elif message['command']=='state':result=worker.state()
                elif message['command']=='capture':
                    with worker.lock:pcm=bytes(worker.device.audio)
                    worker.directory.mkdir(parents=True,exist_ok=True)
                    path=worker.directory/'audio.s16le';path.write_bytes(pcm)
                    with worker.lock:trace={'events':list(worker.session.events),'overflow':worker.session.event_overflow}
                    trace_path=worker.directory/'transfers.json';trace_path.write_text(json.dumps(trace)+'\n')
                    result={'path':str(path),'bytes':len(pcm),'trace':str(trace_path),
                            'clock':worker.audio.reports() if worker.audio else None}
                else:raise ValueError('Unknown worker command')
                print(json.dumps(result),flush=True)
        else:raise ValueError('usage: usbip_worker.py --probe | --serve UID')
        if worker.errors:raise RuntimeError(worker.errors)
    finally:worker.close()
    if worker.errors:raise RuntimeError(worker.errors)


if __name__=='__main__':main()

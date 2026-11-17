"""Bounded live USB PCM transport to a clocked, private PipeWire sink."""
import json
import os
from pathlib import Path
import pwd
import socket
import subprocess


def build_probe():
    root=Path(__file__).resolve().parents[1]
    binary=root/'target/usb-audio-sink/probe'
    binary.parent.mkdir(parents=True,exist_ok=True)
    flags=subprocess.check_output(['pkg-config','--cflags','--libs','libpipewire-0.3'],text=True).split()
    subprocess.run(['cc','-std=c11','-D_GNU_SOURCE','-Wall','-Wextra','-Werror',
                    str(root/'scripts/native/usb_audio_sink.c'),'-o',str(binary),*flags],check=True)
    return binary


class LiveAudio:
    def __init__(self,directory,uid):
        self.directory=Path(directory);self.directory.mkdir(parents=True,exist_ok=True)
        self.uid=uid;self.gid=pwd.getpwuid(uid).pw_gid
        os.chown(self.directory,uid,self.gid)
        self.current=None;self.leases=[]

    def feed(self,pcm):
        if not pcm:return
        if self.current is None:
            index=len(self.leases)
            report=self.directory/f'lease-{index}.json'
            sender,reader=socket.socketpair()
            sender.setsockopt(socket.SOL_SOCKET,socket.SO_SNDBUF,1024*1024)
            sender.setblocking(False)
            binary=Path(__file__).resolve().parents[1]/'target/usb-audio-sink/probe'
            try:
                with (self.directory/f'lease-{index}.log').open('wb') as log:
                    child=subprocess.Popen([str(binary),str(report)],stdin=reader,stdout=log,stderr=log,
                        user=self.uid,group=self.gid,extra_groups=[],
                        env={**os.environ,'XDG_RUNTIME_DIR':f'/run/user/{self.uid}'})
            except BaseException:
                sender.close();raise
            finally:reader.close()
            self.current=dict(child=child,sender=sender,report=report,bytes=0)
            self.leases.append(self.current)
        lease=self.current
        # Never block the USB dispatcher behind an audio consumer. Overflow is
        # a failed qualification, not dropped samples or silently growing RAM.
        sent=lease['sender'].send(pcm)
        if sent!=len(pcm):raise RuntimeError('Live audio transport overflow')
        lease['bytes']+=sent

    def end(self):
        if self.current is not None:
            self.current['sender'].close();self.current=None

    def reports(self):
        if self.current is not None:raise RuntimeError('Audio lease still open')
        results=[]
        for lease in self.leases:
            if lease['child'].wait(timeout=5):raise RuntimeError('Live PipeWire sink failed')
            report=json.loads(lease['report'].read_text())
            report['source_bytes']=lease['bytes'];results.append(report)
        return results

    def close(self):
        self.end()
        for lease in self.leases:
            child=lease['child']
            try:child.wait(timeout=5)
            except subprocess.TimeoutExpired:child.kill();child.wait()


def verify(report,starved=False,expected=192000):
    if report['failed'] or not report['drained'] or report['received']!=expected or report['consumed']!=expected:
        raise ValueError('PipeWire did not consume and drain the complete source')
    events=report['events']
    if sum(e['provided'] for e in events)*4!=expected or any(e['provided']>e['requested'] for e in events):
        raise ValueError('Clock events do not account for complete PCM')
    if len(events)<10 or any(e['num']!=1 or e['denom']!=48000 for e in events):
        raise ValueError('Missing 48 kHz graph clock')
    if any(b['ticks']<=a['ticks'] or b['now']<=a['now'] for a,b in zip(events,events[1:])):
        raise ValueError('Graph clock did not advance monotonically')
    discontinuities=sum(b['ticks']-a['ticks']!=a['requested'] for a,b in zip(events,events[1:]))
    if starved:
        if not report['shortages']:raise ValueError('Injected producer starvation was not detected')
    elif report['shortages'] or discontinuities:
        raise ValueError(f'Positive stream discontinuity: shortages={report["shortages"]}, clock={discontinuities}')
    return dict(starved=starved,shortages=report['shortages'],clock_discontinuities=discontinuities,
                callbacks=len(events),span_ns=events[-1]['now']-events[0]['now'])

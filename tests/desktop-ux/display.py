"""Owned VNC mode admission shared by ARM and x86 UX runners.

Protocol matches scripts/test-gpu-mode.py. A requested QEMU extent is not proof
of the guest's active output or public shell Page viewport.
The verbose ARM workflow additionally requires its latest painted shell overlay
to match the scanout before any launcher input; absent proof never falls back.
"""
import json
from pathlib import Path
import re
import socket
import struct
import time
import oracle
import trace_reader


def exact(peer,count):
    result=b''
    while len(result)<count:
        part=peer.recv(count-len(result))
        if not part:raise RuntimeError('owned VNC disconnected')
        result+=part
    return result


def ppm_size(data):
    parts=data.split(b'\n',3)
    if len(parts)!=4 or parts[0]!=b'P6' or parts[2]!=b'255':raise ValueError('expected complete QEMU P6 RGB scanout')
    match=re.fullmatch(rb'(\d+) (\d+)',parts[1])
    if not match:raise ValueError('invalid PPM extent')
    width,height=map(int,match.groups())
    if width<=0 or height<=0 or len(parts[3])!=width*height*3:raise ValueError('incomplete PPM pixels')
    return width,height


def validate_ready(serial,ppm,width,height,native_output=None):
    actual=ppm_size(ppm)
    modes=re.findall(r'output-mode width=(\d+) height=(\d+)(?=\s|$)',serial)
    viewports=re.findall(r'Shell viewport view=2 width=(\d+) height=(\d+)(?=\s|$)',serial)
    mode=tuple(native_output) if native_output is not None else tuple(map(int,modes[-1])) if modes else None
    viewport=tuple(map(int,viewports[-1])) if viewports else None
    if actual!=(width,height) or mode!=(width,height) or viewport!=(width,height):
        raise ValueError(f'unqualified display: requested={(width,height)} actual={actual} output-mode={mode} shell-viewport={viewport}')
    return {'requested':[width,height],'actual':list(actual),'output_mode':list(mode),'shell_viewport':list(viewport),'ready':True}


def validate_observation(serial,ppm,width,height,initial,offset,layout=None,checkpoint=0):
    # A no-op request need not publish a new output generation. The VNC
    # handshake authenticates this case; requested dimensions alone do not.
    initial_mode=tuple(initial)==(width,height)
    evidence=serial if initial_mode else serial[offset:]
    if initial_mode and evidence.rfind('output-suspended ')>evidence.rfind('output-mode '):
        raise ValueError('current initial output is suspended')
    native_output=layout.get('output') if layout is not None and (initial_mode or layout['sequence']>checkpoint) else None
    result=validate_ready(evidence,ppm,width,height,native_output)
    if native_output is not None:result['native_scanout_layout']=layout['id']
    result['observation_scope']='current-initial-mode' if initial_mode else 'post-request-mode'
    return result


def validate_shell_paint(serial,ppm):
    proof=oracle.latest_proof(serial,2,'overlay')
    if proof is None:raise ValueError('initial shell overlay has not painted')
    if oracle.fingerprint(oracle.parse_ppm(ppm),proof['regions'])!=(proof['source'],proof['count']):
        raise ValueError('latest shell overlay does not match current scanout')
    return {'shell_overlay_samples':proof['count'],'shell_overlay_fingerprint':f'{proof["source"]:016x}'}


def negotiate(session,width,height,timeout=45,require_shell_paint=False):
    if not 1<=width<=65535 or not 1<=height<=65535:raise ValueError('extent exceeds VNC u16 wire representation')
    run=Path(session.configuration['run']).resolve();out=run/'display-preflight';out.mkdir(exist_ok=False)
    started=time.monotonic_ns();deadline=time.monotonic()+timeout
    while 'shell-start status=0' not in session.serial():
        if not session.alive():raise RuntimeError('owned guest exited before shell mode admission')
        if time.monotonic()>deadline:raise TimeoutError('shell startup before mode admission')
        time.sleep(.05)
    trace=trace_reader.Collector(session,out/'trace');checkpoint=trace.collect(force=True) or 0
    offset=len(session.serial());path=Path(session.configuration.get('vnc',run/'vnc.sock')).resolve()
    if path.parent!=run or path.is_symlink():raise ValueError('only the exact owned VNC Unix endpoint is admitted')
    peer=socket.socket(socket.AF_UNIX);peer.settimeout(10)
    try:
        peer.connect(str(path))
        if exact(peer,12)!=b'RFB 003.008\n':raise ValueError('unexpected owned VNC protocol')
        peer.sendall(b'RFB 003.008\n')
        choices=exact(peer,exact(peer,1)[0])
        if 1 not in choices:raise ValueError('owned VNC has no unauthenticated Unix mode')
        peer.sendall(b'\x01')
        if exact(peer,4)!=b'\0'*4:raise ValueError('owned VNC security admission failed')
        peer.sendall(b'\x01');header=exact(peer,24);name=exact(peer,struct.unpack('>I',header[20:])[0])
        initial=list(struct.unpack('>HH',header[:4]))
        peer.sendall(struct.pack('>BBHi',2,0,1,-308))
        requested_ns=time.monotonic_ns()
        peer.sendall(struct.pack('>BBHHBBIHHHHI',251,0,width,height,1,0,0,0,0,width,height,0))
        result={'requested':[width,height],'initial':initial,'server_name':name.decode(errors='replace'),
            'started_ns':started,'requested_ns':requested_ns,'serial_offset':offset,'protocol':'RFB3.8 ExtendedDesktopSize','ready':False,'captures':[]}
        (out/'mode.json').write_text(json.dumps(result,indent=2)+'\n')
        deadline=time.monotonic()+timeout;last_error=None
        while time.monotonic()<deadline:
            if not session.alive():raise RuntimeError('owned guest exited during mode admission')
            trace.collect(force=True)
            serial=session.serial()
            if re.search(r'owner-failure|browserfatal|TEST ?FAIL|panicked at',serial,re.I):raise RuntimeError('guest failure during display admission')
            capture_start=time.monotonic_ns();capture=Path(session.capture(str(out/f'mode-{len(result["captures"]):03}.ppm')))
            capture_end=time.monotonic_ns()
            result['captures'].append({'path':str(capture),'start_ns':capture_start,'end_ns':capture_end,'duration_ms':(capture_end-capture_start)/1e6})
            try:
                pixels=capture.read_bytes()
                checked=validate_observation(serial,pixels,width,height,initial,offset,trace.layouts.current,checkpoint)
                if require_shell_paint:checked.update(validate_shell_paint(serial,pixels))
                result.update(checked,ready_ns=capture_end)
                (out/'mode.json').write_text(json.dumps(result,indent=2)+'\n')
                return peer
            except ValueError as error:
                last_error=str(error);result['last_error']=last_error
                (out/'mode.json').write_text(json.dumps(result,indent=2)+'\n')
            time.sleep(1)
        raise TimeoutError('actual display mode not admitted: '+str(last_error))
    except BaseException:
        peer.close();raise

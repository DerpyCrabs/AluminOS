"""Test-only QEMU WAV write timestamps; not physical speaker presentation."""
import hashlib
import json
from pathlib import Path
import struct
import subprocess
import sys


def environment(directory,base):
    directory=Path(directory).resolve()
    source=Path(__file__).with_name('native')/'audio_write_observer.c'
    library=directory/'audio-write-observer.so'
    command=['cc','-std=c11','-O2','-Wall','-Wextra','-Werror','-fPIC','-shared',str(source),'-o',str(library),'-ldl','-pthread']
    subprocess.run(command,check=True)
    (directory/'audio-observer-build.json').write_text(json.dumps({'command':command,'source_sha256':hashlib.sha256(source.read_bytes()).hexdigest(),'library_sha256':hashlib.sha256(library.read_bytes()).hexdigest()},indent=2)+'\n')
    result=dict(base)
    if result.get('LD_PRELOAD'):raise ValueError('audio observer requires an unambiguous preload environment')
    result.update(LD_PRELOAD=str(library),ALUMINOS_AUDIO_OBSERVER_WAV=str(directory/'usb-audio.wav'),ALUMINOS_AUDIO_OBSERVER_TRACE=str(directory/'usb-audio-writes.bin'))
    return result


def read_records(path):
    data=Path(path).read_bytes()
    if data[:8]!=b'AWTRACE1' or (len(data)-8)%32:raise ValueError('malformed audio write trace')
    records=list(struct.iter_unpack('<QQQQ' if sys.byteorder=='little' else '>QQQQ',data[8:]))
    previous=0
    for begin,end,offset,size in records:
        if end<begin or begin<previous:raise ValueError('audio write timestamps are not monotonic')
        previous=end
    return records


def clip_timing(pcm,start,frames,rate=48000):
    """Delivery deadlines for an ideal sink starting at the first write's end.

    All frames of a write become available at its end timestamp. The maximum
    positive lateness is the initial prebuffer time that this observed delivery
    sequence would require; it is not proof of a physical sink's configuration.
    Intentional silence between independently started clips is excluded.
    """
    if start<0 or frames<=0 or rate<=0:raise ValueError('invalid audio timing range')
    end=start+frames
    writes=[p for p in pcm if p['first_frame']<end and p['first_frame']+p['frames']>start]
    if not writes:raise ValueError('audio timing range is not covered')
    position=start;origin=writes[0]['end_ns'];lateness=[]
    for p in writes:
        first=max(start,p['first_frame']);last=min(end,p['first_frame']+p['frames'])
        if first!=position:raise ValueError('audio timing range has missing/overlapping frames')
        # Keep integer frame-time units until the final rounded-up ns result.
        lateness.append((p['end_ns']-origin)*rate-(first-start)*1_000_000_000)
        position=last
    if position!=end:raise ValueError('audio timing range is not covered')
    required=max(0,max(lateness))
    return {'first_frame':start,'frames':frames,'writes':len(writes),
            'delivery_span_ns':writes[-1]['end_ns']-origin,
            'max_interwrite_ns':max((b['end_ns']-a['end_ns'] for a,b in zip(writes,writes[1:])),default=0),
            'required_initial_prebuffer_ns':(required+rate-1)//rate,
            'delivery_lag_range_ns':(max(lateness)-min(lateness)+rate-1)//rate}


def verify(directory,frames,clips=()):
    records=read_records(Path(directory)/'usb-audio-writes.bin')
    pcm=[];expected=44
    for begin,end,offset,size in records:
        if offset<44:continue # Initial WAV header and final size updates.
        if offset!=expected or size%4:raise ValueError('audio write trace has missing/overlapping PCM')
        expected+=size
        if size:pcm.append({'begin_ns':begin,'end_ns':end,'first_frame':(offset-44)//4,'frames':size//4})
    if not pcm or expected!=44+frames*4:raise ValueError('audio write trace does not cover capture')
    result={'writes':len(pcm),'frames':frames,'max_write_duration_ns':max(p['end_ns']-p['begin_ns'] for p in pcm),'scope':'WAV backend fwrite calls, not physical presentation','continuity_verified':False}
    result['clips']=[clip_timing(pcm,start,count) for start,count in clips]
    (Path(directory)/'usb-audio-write-timing.json').write_text(json.dumps({'summary':result,'writes':pcm},indent=2)+'\n')
    return result

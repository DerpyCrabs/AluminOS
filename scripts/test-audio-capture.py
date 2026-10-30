#!/usr/bin/env python3
"""Check real QEMU WAV sink output, allowing backend silence and resampling."""
import array
import sys
import wave
with wave.open(sys.argv[1], 'rb') as stream:
    assert stream.getnchannels()==2 and stream.getsampwidth()==2
    assert stream.getframerate()==44100  # QEMU WAV backend default
    samples=array.array('h',stream.readframes(stream.getnframes()))
    if sys.byteorder!='little':samples.byteswap()
    left=samples[::2];right=samples[1::2]
    assert len(left)>=8000, f'truncated audio: {len(left)}'
    audible=[(a,b) for a,b in zip(left,right) if abs(a)>2000]
    assert len(audible)>6000, f'insufficient played samples: {len(audible)}'
    assert max(abs(a+b) for a,b in audible)<8, 'stereo channel identity lost'
    crossings=sum((a<0)!=(b<0) for a,b in zip(left,left[1:]))
    assert 350<crossings<550, f'unexpected tone crossings: {crossings}'
print(f'PASS: real stereo PCM capture, frames={len(left)} crossings={crossings}')

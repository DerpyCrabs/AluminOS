#!/usr/bin/env python3
"""Negative controls for known-source extent, frequency and stereo identity."""
import array,math,subprocess,sys,time,wave
from pathlib import Path
root=Path(__file__).resolve().parents[2];output=root/'target/browser-audio-capture-tests'/str(time.time_ns());output.mkdir(parents=True)
for name,seconds,frequency,opposite,rate,copies,expected in [('full',.5,440,True,44100,1,True),('lost-start',.42,440,True,44100,1,False),('wrong-tone',.5,1000,True,44100,1,False),('same-channel',.5,440,False,44100,1,False),('silence',.5,0,True,44100,1,False),('wrong-rate',.5,440,True,48000,1,False),('lifecycle-full',1,440,True,44100,2,True),('lifecycle-one-clip',.5,440,True,44100,2,False),('lifecycle-lost-start',.84,440,True,44100,2,False)]:
    samples=array.array('h')
    for frame in range(round(rate*seconds)):
        sample=round(8192*math.sin(2*math.pi*frequency*frame/rate)) if frequency else 0
        samples.extend((sample,-sample if opposite else sample))
    if sys.byteorder!='little':samples.byteswap()
    path=output/f'{name}.wav'
    with wave.open(str(path),'wb') as stream:
        stream.setnchannels(2);stream.setsampwidth(2);stream.setframerate(rate);stream.writeframes(samples.tobytes())
    result=subprocess.run([sys.executable,str(root/'scripts/test-browser-audio-capture.py'),str(path),str(copies)],capture_output=True,timeout=10)
    (output/f'{name}.txt').write_bytes(result.stdout+result.stderr)
    assert (result.returncode==0)==expected,name
print('PASS: one/two complete sources accepted; lost start, one-clip lifecycle, wrong tone, channel identity, silence and rate rejected')

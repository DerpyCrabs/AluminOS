#!/usr/bin/env python3
"""Executable negative controls for the real QEMU capture acceptance gate."""
import array
from pathlib import Path
import subprocess
import sys
import wave
root=Path(__file__).resolve().parents[1]
output=root/'target/audio-capture-regression'
output.mkdir(parents=True,exist_ok=True)
for name,rate,channels,tone,opposite,expected in [
    ('good',44100,2,1000,True,True),
    ('silence',44100,2,0,True,False),
    ('wrong-rate',48000,2,1000,True,False),
    ('mono',44100,1,1000,True,False),
    ('same-channels',44100,2,1000,False,False),
    ('wrong-tone',44100,2,100,True,False),
]:
    samples=array.array('h')
    for frame in range(10584):
        sample=6000 if tone and (frame*tone*2//rate)%2==0 else -6000 if tone else 0
        samples.extend([sample] if channels==1 else [sample,-sample if opposite else sample])
    if sys.byteorder!='little':samples.byteswap()
    path=output/f'{name}.wav'
    with wave.open(str(path),'wb') as stream:
        stream.setnchannels(channels);stream.setsampwidth(2);stream.setframerate(rate)
        stream.writeframes(samples.tobytes())
    result=subprocess.run([sys.executable,str(root/'scripts/test-audio-capture.py'),str(path)],capture_output=True)
    (output/f'{name}.txt').write_bytes(result.stdout+result.stderr)
    assert (result.returncode==0)==expected,(name,result.returncode)
print('PASS: valid tone accepted; silence, rate, channels, identity and tone negatives rejected')

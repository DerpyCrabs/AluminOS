#!/usr/bin/env python3
"""Real decoded 440Hz media capture; silence and diagnostic tones cannot pass."""
import array,statistics,sys,wave
with wave.open(sys.argv[1],'rb') as sound:
    assert sound.getnchannels()==2 and sound.getsampwidth()==2 and sound.getframerate()==44100
    samples=array.array('h',sound.readframes(sound.getnframes()))
    if sys.byteorder!='little':samples.byteswap()
left,right=samples[::2],samples[1::2]
audible=[(a,b) for a,b in zip(left,right) if abs(a)>1500]
copies=int(sys.argv[2]) if len(sys.argv)>2 else 1
assert copies in (1,2), 'unknown media extent'
assert len(audible)>19000*copies,f'media not played: audible frames={len(audible)}'
assert max(abs(a+b) for a,b in audible)<8,'stereo source identity changed'
crossings=[i for i in range(1,len(left)) if (left[i]<0)!=(left[i-1]<0) and max(abs(left[i]),abs(left[i-1]))>10]
periods=[b-a for a,b in zip(crossings,crossings[1:]) if b-a<100]
median=statistics.median(periods)
assert 45<median<55,f'wrong decoded source frequency: half-period={median}'
print(f'PASS: genuine decoded stereo440Hz media audible-frames={len(audible)} half-period={median}')

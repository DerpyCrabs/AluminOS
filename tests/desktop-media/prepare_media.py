#!/usr/bin/env python3
"""Provision deterministic host-served acceptance inputs in this runner's cache.

These files belong to the host backend. They are not persistent guest storage or
proof of native decoding/output. Existing differing data is preserved and rejected.
"""
import argparse,array,hashlib,io,json,math,struct,sys,wave,zlib
from pathlib import Path

def inputs():
    sound=io.BytesIO();samples=array.array('h')
    for frame in range(48000*4):
        value=round(8192*math.sin(2*math.pi*440*frame/48000))
        samples.extend((value,-value))
    if sys.byteorder!='little':samples.byteswap()
    with wave.open(sound,'wb') as output:
        output.setnchannels(2);output.setsampwidth(2);output.setframerate(48000);output.writeframes(samples.tobytes())
    def chunk(kind,data):return struct.pack('>I',len(data))+kind+data+struct.pack('>I',zlib.crc32(kind+data))
    rows=bytearray()
    for y in range(180):
        rows.append(0)
        for x in range(320):rows.extend(((220,40,60),(30,160,80),(30,100,230),(240,190,20))[(y//90)*2+x//160])
    image=b'\x89PNG\r\n\x1a\n'+chunk(b'IHDR',struct.pack('>IIBBBBB',320,180,8,2,0,0,0))+chunk(b'IDAT',zlib.compress(bytes(rows),9))+chunk(b'IEND',b'')
    return {'arm-notes.txt':b'Derp ARM acceptance document\n','arm-tone.wav':sound.getvalue(),'arm-colors.png':image}

def provision(directory):
    directory=directory.resolve();root=Path(__file__).resolve().parents[2]
    if not any(directory.is_relative_to(root/name) for name in ('target','artifacts')):
        raise ValueError('acceptance inputs must stay in checkout-root target/ or artifacts/')
    directory.mkdir(parents=True,exist_ok=True)
    records={}
    # Validate every pre-existing fixture before changing any file.
    files=inputs()
    for name,data in files.items():
        path=directory/name
        if path.is_symlink() or (path.exists() and path.read_bytes()!=data):raise ValueError(f'preserve differing fixture: {path}')
    for name,data in files.items():
        path=directory/name
        if not path.exists():path.write_bytes(data)
        records[name]={'bytes':len(data),'sha256':hashlib.sha256(data).hexdigest()}
    return records

if __name__=='__main__':
    p=argparse.ArgumentParser();p.add_argument('directory',type=Path);a=p.parse_args()
    print(json.dumps(provision(a.directory),indent=2))

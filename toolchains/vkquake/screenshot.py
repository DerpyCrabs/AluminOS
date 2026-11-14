# SPDX-License-Identifier: MIT
"""Read a game-produced PNG from a stopped guest's disposable ext4 root."""
import json
import re
import struct
import subprocess
import zlib


def validate_png(data):
    if data[:8]!=b'\x89PNG\r\n\x1a\n':raise ValueError('not a PNG screenshot')
    offset=8;size=None;ended=False;image=False
    while offset<len(data):
        if offset+12>len(data):raise ValueError('truncated PNG chunk')
        length=struct.unpack_from('>I',data,offset)[0];end=offset+12+length
        if end>len(data):raise ValueError('truncated PNG payload')
        kind=data[offset+4:offset+8];payload=data[offset+8:end-4]
        if zlib.crc32(kind+payload)!=struct.unpack_from('>I',data,end-4)[0]:raise ValueError('PNG checksum mismatch')
        if kind==b'IHDR':
            if size or offset!=8 or length!=13:raise ValueError('invalid PNG header')
            size=struct.unpack_from('>II',payload)
        if kind==b'IDAT':image=True
        if kind==b'IEND':
            if length or end!=len(data):raise ValueError('invalid PNG end')
            ended=True
        offset=end
    if not size or min(size)==0 or not ended or not image:raise ValueError('incomplete PNG')
    return size


def extract(root,game_directory,directory):
    receipt=json.loads((directory/'game-screenshot.json').read_text())
    if receipt.get('error'):raise RuntimeError(receipt['error'])
    name=receipt['filename']
    if not re.fullmatch(r'[A-Za-z0-9_.-]+\.png',name):raise ValueError('unsafe screenshot name')
    result=subprocess.run(['debugfs','-R','cat '+game_directory+'/'+name,str(root)],check=True,capture_output=True)
    width,height=validate_png(result.stdout)
    (directory/'game.png').write_bytes(result.stdout)
    receipt.update(width=width,height=height,extracted=True)
    (directory/'game-screenshot.json').write_text(json.dumps(receipt,indent=2))
    return receipt

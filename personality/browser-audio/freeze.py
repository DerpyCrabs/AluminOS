#!/usr/bin/env python3
"""Freeze an explicitly hashed ARM platform object; never alter engine archives."""
import hashlib,re,shutil,sys
from pathlib import Path

def freeze(selection,output):
    match=re.fullmatch(r'(.+)@([0-9a-f]{64})',selection)
    if not match:raise ValueError('audio object requires absolute-path@sha256')
    source=Path(match[1]);output=Path(output)
    if not source.is_absolute() or not source.is_file() or source.is_symlink() or source.resolve()!=source:
        raise ValueError('audio object must be a real absolute file')
    data=source.read_bytes()
    if hashlib.sha256(data).hexdigest()!=match[2]:raise ValueError('audio object SHA256 mismatch')
    if len(data)<64 or len(data)>16*1024*1024 or data[:6]!=b'\x7fELF\x02\x01' or data[16:20]!=b'\x01\0\xb7\0':
        raise ValueError('audio object must be a bounded ARM64 relocatable ELF')
    with output.open('xb') as target:target.write(data)
    output.chmod(0o444)
    print(hashlib.sha256(output.read_bytes()).hexdigest(),output)
if __name__=='__main__':freeze(sys.argv[1],Path(sys.argv[2]))

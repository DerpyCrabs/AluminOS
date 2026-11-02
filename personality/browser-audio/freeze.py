#!/usr/bin/env python3
"""Freeze an explicitly hashed target platform object; never alter engine archives."""
import argparse,hashlib,re
from pathlib import Path
import sys
sys.path.insert(0,str(Path(__file__).resolve().parents[2]/"toolchains/cxx"))
import input_cache

def freeze(selection,output,target='aarch64'):
    if target not in ('aarch64','x86_64'):raise ValueError('unsupported audio object target')
    match=re.fullmatch(r'(.+)@([0-9a-f]{64})',selection)
    if not match:raise ValueError('audio object requires absolute-path@sha256')
    source=Path(match[1]);output=Path(output)
    if not source.is_absolute() or not source.is_file() or source.is_symlink() or source.resolve()!=source:
        raise ValueError('audio object must be a real absolute file')
    data=source.read_bytes()
    if hashlib.sha256(data).hexdigest()!=match[2]:raise ValueError('audio object SHA256 mismatch')
    machine={'aarch64':183,'x86_64':62}[target]
    if len(data)<64 or len(data)>16*1024*1024 or data[:6]!=b'\x7fELF\x02\x01' or data[16:20]!=b'\x01\0'+machine.to_bytes(2,'little'):
        raise ValueError(f'audio object must be a bounded {target} relocatable ELF')
    input_cache.copy(source, output)
    output.chmod(0o444)
    print(hashlib.sha256(output.read_bytes()).hexdigest(),output)
if __name__=='__main__':
    parser=argparse.ArgumentParser();parser.add_argument('selection');parser.add_argument('output',type=Path)
    parser.add_argument('--target',choices=('aarch64','x86_64'),default='aarch64')
    args=parser.parse_args();freeze(args.selection,args.output,args.target)

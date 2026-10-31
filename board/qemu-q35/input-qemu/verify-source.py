#!/usr/bin/env python3
"""Authenticate the separate native-desktop input correction, without editing it."""
import argparse,hashlib,json
from pathlib import Path
def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('source',type=Path);parser.add_argument('--base',action='store_true')
    parser.add_argument('--binary',type=Path);args=parser.parse_args()
    lock=json.loads(Path(__file__).with_name('source-lock.json').read_text())
    records=lock['base_source_sha256' if args.base else 'candidate_source_sha256']
    for name,digest in records.items():
        path=args.source/name
        if path.is_symlink() or hashlib.sha256(path.read_bytes()).hexdigest()!=digest:
            raise ValueError('source mismatch: '+name)
    if args.binary:
        if args.base:digest=lock['base_binary']
        else:
            dependencies=Path(__file__).resolve().parents[3]/'xtask/dependencies.txt'
            digest=next(row.split('=',1)[1] for row in dependencies.read_text().splitlines() if row.startswith('qemu_x86_desktop_input_binary='))
        if args.binary.is_symlink() or hashlib.sha256(args.binary.read_bytes()).hexdigest()!=digest:
            raise ValueError('binary mismatch')
    print('PASS authenticated '+('original' if args.base else 'input-corrected')+' native desktop emulator')
if __name__=='__main__':main()

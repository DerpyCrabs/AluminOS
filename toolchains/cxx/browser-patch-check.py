#!/usr/bin/env python3
"""Reconstruct only patched files from pinned archives; no source-tree overwrite."""
import os, re, socket, subprocess, tarfile, tempfile
from pathlib import Path
if socket.gethostname().split('.')[0]!='spark-a862': raise SystemExit('Spark 2 only')
h=Path(__file__).resolve().parent;p=h.parents[1]/'personality/libc/patches'
w=Path(os.environ.get('CXX_WORK',str(Path.home()/'Projects/AluminOS-cxx-entry')))
cases=[('png','png-1.6.50.tar.gz',['libpng-1.6.50-apng.patch']),
       ('ffmpeg','ffmpeg-7.1.1.tar.xz',['ffmpeg-aluminos.patch']),
       ('ladybird','ladybird.tar.gz',['ladybird.patch','ladybird-engine.patch','ladybird-webgl-cpu.patch','ladybird-native-bindings.patch']),
       ('icu','icu-78.1.tar.gz',['icu-aluminos.patch']),
       ('libtommath','libtommath-1.3.0.tar.gz',['libtommath-aluminos.patch']),
       ('llvm/libcxx','libcxx-19.1.1.src.tar.xz',['libcxx-aluminos-locale.patch']),
       ('openssl','openssl-3.5.3.tar.gz',['openssl-aluminos.patch']),
       ('zlib','zlib-1.3.1.tar.gz',['zlib-aluminos.patch']),
       ('skia','skia-144.tar.gz',['skia-aluminos.patch','skia-path-edit.patch','skia-debug-aluminos.patch','skia-cpu-pathops.patch']),
       ('sdl','sdl-3.2.28.tar.gz',['sdl-aluminos.patch'])]
for tree,archive,patches in cases:
    texts=[(p/x).read_text() for x in patches]
    files=set(re.findall(r'^\+\+\+ [^/\s]+/(\S+)', '\n'.join(texts),re.M))
    old=set(re.findall(r'^--- [^/\s]+/(\S+)', '\n'.join(texts),re.M))
    with tempfile.TemporaryDirectory(prefix='browser-patch-check.',dir=w) as tmp:
        root=Path(tmp)
        with tarfile.open(w/'downloads'/archive) as tar:
            top=tar.getmembers()[0].name.split('/')[0]
            for name in old:
                dest=root/name;dest.parent.mkdir(parents=True,exist_ok=True)
                dest.write_bytes(tar.extractfile(top+'/'+name).read())
        for patch in patches:
            subprocess.run(['patch','--batch','--fuzz=0','-p1','-i',str(p/patch)],cwd=root,check=True,stdout=subprocess.DEVNULL)
        for name in files:
            if (root/name).read_bytes()!=(w/'native-source'/tree/name).read_bytes():
                raise SystemExit('Patched source mismatch: '+tree+'/'+name)
    print(tree+': clean archive + exact patches matches working source files')

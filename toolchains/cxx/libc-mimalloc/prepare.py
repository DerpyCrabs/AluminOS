#!/usr/bin/env python3
"""Prepare a private source copy only; never alters accepted libc or archives."""
import hashlib,pathlib,sys,tarfile,json
PIN='72f6a8e721ff86528c74d390c0284734b306d0556527c0571d789d79ab8aa89d'
a=pathlib.Path(sys.argv[1]);out=pathlib.Path(sys.argv[2]);assert not out.exists()
assert sys.argv[3:] in ([], ['--prefetch-next'])
assert hashlib.sha256(a.read_bytes()).hexdigest()==PIN
out.mkdir(parents=True)
with tarfile.open(a) as t:t.extractall(out,filter='data')
s=out/'mimalloc-2406cc5f3ab6d6e54fe560cdd66fa46eee775312'
if sys.argv[3:]:
    # Experimental owner-only hint. The next block remains free and owned by
    # this page; no payload is read and the allocator's ordering is unchanged.
    p=s/'src/alloc.c';v=p.read_text()
    needle='  page->free = mi_block_next(page, block);\n  page->used++;'
    assert v.count(needle)==1
    v=v.replace(needle,needle+'\n  if (page->free != NULL) { __builtin_prefetch(page->free, 0, 3); }',1)
    p.write_text(v)
p=s/'src/prim/prim.c';v=p.read_text();needle='#if defined(_WIN32)';assert v.count(needle)==1
v=v.replace(needle,'#if defined(__aluminos__)\n#include "aluminos/prim.c"\n\n#elif defined(_WIN32)',1);p.write_text(v)
d=s/'src/prim/aluminos';d.mkdir();(d/'prim.c').write_bytes(pathlib.Path(__file__).with_name('prim-aluminos.c').read_bytes())
# Suppress OS process constructors: explicit foreground initialization is required.
p=s/'src/prim/prim.c';v=p.read_text();v=v.replace('#ifndef MI_PRIM_HAS_PROCESS_ATTACH','#if !defined(MI_PRIM_HAS_PROCESS_ATTACH) && !defined(__aluminos__)',1);p.write_text(v)
# Native compiler TLS (-mtp=el1); do not access Linux/glibc TLS registers/slots.
p=s/'include/mimalloc/prim.h';v=p.read_text();needle='#if defined(__GNUC__) && ( \\'
assert v.count(needle)==1;v=v.replace(needle,'#if !defined(__aluminos__) && defined(__GNUC__) && ( \\',1);p.write_text(v)
# C ABI only: mlibc's freestanding C++ headers do not supply shared_ptr.
p=s/'include/mimalloc.h';v=p.read_text();needle='#ifdef __cplusplus\n\n#include <cstddef>'
assert v.count(needle)==1;v=v.replace(needle,'#if defined(__cplusplus) && !defined(__aluminos__)\n\n#include <cstddef>',1);p.write_text(v)
(out/'prepared-hashes.json').write_text(json.dumps({str(p.relative_to(out)):hashlib.sha256(p.read_bytes()).hexdigest() for p in sorted(out.rglob('*')) if p.is_file()},indent=2)+'\n')

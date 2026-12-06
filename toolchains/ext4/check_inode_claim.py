# SPDX-License-Identifier: GPL-2.0-only
"""Allocation metadata compared with e2fsprogs, including rejected mutations."""
import ctypes as C
import re
import shutil
import struct
import subprocess


def check(lib, image, crc):
    library = C.CDLL(str(lib))
    find = library.aluminos_ext4_inode_find
    find.argtypes = [C.c_void_p,C.c_size_t,C.c_uint64,C.c_uint32,C.c_void_p,C.c_void_p,C.c_size_t,C.POINTER(C.c_uint32)]
    find.restype = C.c_int
    claim = library.aluminos_ext4_inode_claim
    claim.argtypes = [C.c_void_p,C.c_size_t,C.c_uint64,C.c_uint32,C.c_void_p,C.c_size_t,C.c_void_p,C.c_size_t]
    claim.restype = C.c_int
    alloc_claim = library.aluminos_ext4_inode_alloc_claim
    alloc_claim.argtypes = [C.c_void_p,C.c_size_t,C.c_uint64,C.c_uint32,C.c_void_p,C.c_size_t,C.c_void_p,C.c_size_t,C.c_int,C.POINTER(C.c_uint32)]
    alloc_claim.restype = C.c_int
    sample = image.with_name('inode-claim.raw')
    shutil.copyfile(image, sample)
    empty = image.with_name('inode-claim-empty')
    empty.write_bytes(b'')
    def debug(command):
        result = subprocess.run(['debugfs','-w','-R',command,str(sample)], capture_output=True, check=True)
        with sample.with_suffix('.debug.log').open('ab') as log:
            log.write(result.stdout + result.stderr)
        return result.stdout
    def read():
        with sample.open('rb') as disk:
            disk.seek(1024);s=disk.read(1024)
            disk.seek(4096);g=disk.read(64)
            address=struct.unpack_from('<I',g,4)[0]|struct.unpack_from('<I',g,36)[0]<<32
            disk.seek(address*4096);b=disk.read(4096)
        return s,g,b
    before = read()
    output = C.c_uint32(0xdeadbeef)
    assert find(before[0],1024,sample.stat().st_size,0,before[1],before[2],4096,C.byref(output)) == 0
    number = output.value
    allocated = int(re.search(rb'Allocated inode: (\d+)', debug('write '+str(empty)+' /claimed'))[1])
    assert allocated == number
    after = read()
    calls = 1
    def invoke(data=before, ino=number, accept=False):
        nonlocal calls
        buffers=[C.create_string_buffer(v,len(v)) for v in data]
        rc=claim(buffers[0],1024,sample.stat().st_size,ino,buffers[1],64,buffers[2],4096)
        result=tuple(b.raw for b in buffers);calls+=1
        assert (rc==0)==accept,(ino,rc)
        if not accept:assert result==data,'rejected claim mutated buffers'
        return result
    result=invoke(accept=True)
    assert result[1:] == after[1:], 'allocation differs from e2fsprogs'
    assert result[0][16:20] == after[0][16:20]
    expected=bytearray(before[0])
    struct.pack_into('<I',expected,16,struct.unpack_from('<I',expected,16)[0]-1)
    struct.pack_into('<I',expected,1020,crc(0xffffffff,bytes(expected[:1020]),1020))
    assert result[0] == bytes(expected)
    # Combined single-pass alloc+claim must produce byte-identical buffers and inode number.
    ac_bufs = [C.create_string_buffer(v, len(v)) for v in before]
    ac_out = C.c_uint32(0xdeadbeef)
    assert alloc_claim(ac_bufs[0], 1024, sample.stat().st_size, 0, ac_bufs[1], 64, ac_bufs[2], 4096, 0, C.byref(ac_out)) == 0
    assert ac_out.value == number
    assert tuple(b.raw for b in ac_bufs) == result
    calls += 1
    invoke(result)  # double allocation
    for ino in (0,2,8,10,0xffffffff):invoke(ino=ino)
    for component,length in enumerate((1024,64,4096)):
        for offset in range(length):
            bad=list(before);changed=bytearray(bad[component]);changed[offset]^=1;bad[component]=bytes(changed)
            invoke(tuple(bad))
            sentinel=C.c_uint32(0xdeadbeef)
            assert find(bad[0],1024,sample.stat().st_size,0,bad[1],bad[2],4096,C.byref(sentinel)) != 0
            assert sentinel.value == 0xdeadbeef
            calls+=1
    seed=crc(0xffffffff,before[0][104:120],16)
    def sign(s,g,b):
        bits=struct.unpack_from('<I',s,40)[0]
        checksum=crc(seed,bytes(b),bits//8)
        struct.pack_into('<H',g,26,checksum&65535);struct.pack_into('<H',g,58,checksum>>16)
        struct.pack_into('<H',g,30,0);struct.pack_into('<H',g,30,crc(crc(seed,bytes(4),4),bytes(g),64)&65535)
        struct.pack_into('<I',s,1020,crc(0xffffffff,bytes(s[:1020]),1020))
    for field in ('free','total','reserved','unused','lazy','table','padding','full'):
        s,g,b=map(bytearray,before)
        if field=='free':struct.pack_into('<H',g,14,0)
        if field=='total':struct.pack_into('<I',s,16,0)
        if field=='reserved':b[0]&=~1
        if field=='unused':struct.pack_into('<H',g,28,struct.unpack_from('<I',s,40)[0])
        if field=='lazy':struct.pack_into('<H',g,18,struct.unpack_from('<H',g,18)[0]|1)
        if field=='table':struct.pack_into('<H',g,18,struct.unpack_from('<H',g,18)[0]&~4)
        if field=='padding':
            if struct.unpack_from('<I',s,40)[0]==32768:continue
            b[-1]&=0x7f
        if field=='full':
            b[:]=b'\xff'*4096
            struct.pack_into('<H',g,14,0);struct.pack_into('<H',g,46,0)
            struct.pack_into('<H',g,28,0);struct.pack_into('<H',g,50,0)
            struct.pack_into('<I',s,16,0)
        sign(s,g,b);data=tuple(map(bytes,(s,g,b)));invoke(data)
        sentinel=C.c_uint32(0xdeadbeef)
        rc=find(data[0],1024,sample.stat().st_size,0,data[1],data[2],4096,C.byref(sentinel))
        assert rc!=0 and sentinel.value==0xdeadbeef
        if field=='full':assert rc==-28
        calls+=1
    # Reusing a retired inode must not move the table high-water mark backward.
    debug('rm /claimed')
    reused=read()
    assert find(reused[0],1024,sample.stat().st_size,0,reused[1],reused[2],4096,C.byref(output))==0
    assert output.value==number
    allocated=int(re.search(rb'Allocated inode: (\d+)',debug('write '+str(empty)+' /reused'))[1])
    assert allocated==number
    recreated=read();native=invoke(reused,accept=True)
    assert native[1:]==recreated[1:]
    # Publish only the independently checked native metadata into Linux's
    # initialized inode/name fixture, then require a clean filesystem check.
    with sample.open('r+b') as disk:
        disk.seek(1024);disk.write(native[0]);disk.seek(4096);disk.write(native[1])
        address=struct.unpack_from('<I',native[1],4)[0]|struct.unpack_from('<I',native[1],36)[0]<<32
        disk.seek(address*4096);disk.write(native[2])
    checked=subprocess.run(['e2fsck','-fn',str(sample)],capture_output=True)
    sample.with_suffix('.fsck.log').write_bytes(checked.stdout+checked.stderr)
    assert checked.returncode==0,checked.stdout+checked.stderr
    return calls

# SPDX-License-Identifier: GPL-2.0-only
"""Independent disk-byte oracle for the imported Linux bitmap mutation core."""
import ctypes as C
import struct

def check(lib,image,crc):
    native=C.CDLL(str(lib)).aluminos_ext4_bitmap_change
    callback=C.CFUNCTYPE(C.c_int,C.c_void_p,C.c_uint64,C.c_uint32)
    native.argtypes=[C.c_void_p,C.c_size_t,C.c_uint64,C.c_uint32,C.c_void_p,C.c_size_t,C.c_void_p,C.c_size_t,C.c_uint32,C.c_uint32,C.c_int,callback,C.c_void_p]
    native.restype=C.c_int
    with image.open('rb') as disk:
        disk.seek(1024);sb=disk.read(1024);disk.seek(4096);gd=disk.read(64)
        address=struct.unpack_from('<I',gd,0)[0]|(struct.unpack_from('<I',gd,32)[0]<<32)
        disk.seek(address*4096);bitmap=disk.read(4096)
    seed=crc(0xffffffff,sb[104:120],16)
    def checksums(s,g,b):
        bsum=crc(seed,bytes(b),4096)
        struct.pack_into('<H',g,24,bsum&65535);struct.pack_into('<H',g,56,bsum>>16)
        struct.pack_into('<H',g,30,0)
        struct.pack_into('<H',g,30,crc(crc(seed,bytes(4),4),bytes(g),64)&65535)
        struct.pack_into('<I',s,1020,crc(0xffffffff,bytes(s[:1020]),1020))
    def expected(s,g,b,first,count,allocate):
        s,g,b=bytearray(s),bytearray(g),bytearray(b)
        for i in range(first,first+count):
            if allocate:b[i//8]|=1<<(i%8)
            else:b[i//8]&=~(1<<(i%8))
        delta=-count if allocate else count
        free=struct.unpack_from('<H',g,12)[0]|(struct.unpack_from('<H',g,44)[0]<<16)
        struct.pack_into('<H',g,12,(free+delta)&65535);struct.pack_into('<H',g,44,(free+delta)>>16)
        free=struct.unpack_from('<I',s,12)[0]|(struct.unpack_from('<I',s,344)[0]<<32)
        struct.pack_into('<I',s,12,(free+delta)&0xffffffff);struct.pack_into('<I',s,344,(free+delta)>>32)
        checksums(s,g,b);return bytes(s),bytes(g),bytes(b)
    calls=0
    allow=callback(lambda owner,block,count:1)
    deny=callback(lambda owner,block,count:0)
    def invoke(before,first,count,allocate,accept=True,predicate=allow):
        nonlocal calls
        buffers=[C.create_string_buffer(v,len(v)) for v in before]
        rc=native(buffers[0],1024,128*1024*1024,0,buffers[1],64,buffers[2],4096,first,count,allocate,predicate,None)
        after=tuple(b.raw for b in buffers);calls+=1
        assert (rc==0)==accept,(first,count,allocate,rc)
        if not accept:assert after==before,'rejected allocation changed caller buffers'
        return after
    first=next(i for i in range(32768-1024) if all(not(bitmap[j//8]>>(j%8)&1) for j in range(i,i+1024)))
    original=(sb,gd,bitmap)
    for offset,count in [(0,1),(1,31),(7,32),(31,33),(0,512),(3,513),(0,1024)]:
        start=first+offset
        allocated=invoke(original,start,count,1)
        assert allocated==expected(*original,start,count,1)
        invoke(allocated,start,count,1,False)
        assert invoke(allocated,start,count,0)==original
        invoke(original,start,count,0,False)
    for start,count,mode in [(first,0,1),(32768,1,1),(32767,2,1),(0xffffffff,1,1),(first,0xffffffff,1),(first,1,2)]:
        invoke(original,start,count,mode,False)
    invoke(original,first,1,1,False,deny)
    for offset in range(4096):
        bad=bytearray(bitmap);bad[offset]^=1
        invoke((sb,gd,bytes(bad)),first,1,1,False)
    # Correct checksums do not excuse inconsistent counters or lazy bitmaps.
    for kind in range(4):
        s,g,b=bytearray(sb),bytearray(gd),bytearray(bitmap)
        if kind==0:struct.pack_into('<H',g,12,0)
        if kind==1:struct.pack_into('<I',s,12,0)
        if kind==2:struct.pack_into('<H',g,18,struct.unpack_from('<H',g,18)[0]|2)
        if kind==3:struct.pack_into('<I',s,4,32768-17) # unmarked end padding
        checksums(s,g,b)
        invoke((bytes(s),bytes(g),bytes(b)),first,1,1,False)
    # A short final group must keep every bit beyond the volume allocated.
    s,g,b=expected(*original,32768-17,17,1)
    s,g,b=bytearray(s),bytearray(g),bytearray(b)
    struct.pack_into('<I',s,4,32768-17);checksums(s,g,b)
    partial=bytes(s),bytes(g),bytes(b)
    allocated=invoke(partial,first,33,1)
    assert allocated==expected(*partial,first,33,1)
    assert invoke(allocated,first,33,0)==partial
    invoke(partial,32768-18,2,1,False)
    # Round-trip staging must restore every disk byte, independently accepted
    # by e2fsprogs. Only a disposable image is ever written by this test.
    import shutil
    import subprocess
    result=image.with_name('bitmap-roundtrip.raw')
    shutil.copyfile(image,result)
    allocated=invoke(original,first,513,1)
    restored=invoke(allocated,first,513,0)
    with result.open('r+b') as disk:
        disk.seek(1024);disk.write(restored[0]);disk.seek(4096);disk.write(restored[1])
        disk.seek(address*4096);disk.write(restored[2])
    check=subprocess.run(['e2fsck','-fn',str(result)],capture_output=True)
    result.with_suffix('.fsck.log').write_bytes(check.stdout+check.stderr)
    assert check.returncode==0,check.stdout+check.stderr
    return calls

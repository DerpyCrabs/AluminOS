# SPDX-License-Identifier: GPL-2.0-only
"""Compare inode reclamation with e2fsprogs on a disposable empty file."""
import ctypes as C
import shutil
import struct
import subprocess


def check(lib, image, crc):
    native=C.CDLL(str(lib)).aluminos_ext4_inode_release
    native.argtypes=[C.c_void_p,C.c_size_t,C.c_uint64,C.c_uint32,C.c_void_p,C.c_size_t,C.c_void_p,C.c_size_t,C.c_void_p,C.c_size_t]
    native.restype=C.c_int
    verify=C.CDLL(str(lib)).aluminos_ext4_inode
    verify.argtypes=[C.c_void_p,C.c_size_t,C.c_uint64,C.c_uint32,C.c_void_p,C.c_size_t]
    verify.restype=C.c_int
    sample=image.with_name('inode-release.raw');shutil.copyfile(image,sample)
    empty=image.with_name('inode-release-empty');empty.write_bytes(b'')
    def debug(command):
        run=subprocess.run(['debugfs','-w','-R',command,str(sample)],capture_output=True,check=True)
        with sample.with_suffix('.debug.log').open('ab') as log:log.write(run.stdout+run.stderr)
        return run.stdout
    import re
    output=debug('write '+str(empty)+' /release-me')
    number=int(re.search(rb'Allocated inode: (\d+)',output)[1])
    def read():
        with sample.open('rb') as disk:
            disk.seek(1024);s=disk.read(1024);bits=struct.unpack_from('<I',s,40)[0]
            group=(number-1)//bits;offset=4096+64*group
            disk.seek(offset);g=disk.read(64)
            address=struct.unpack_from('<I',g,4)[0]|(struct.unpack_from('<I',g,36)[0]<<32)
            table=struct.unpack_from('<I',g,8)[0]|(struct.unpack_from('<I',g,40)[0]<<32)
            disk.seek(address*4096);b=disk.read(4096)
            disk.seek(table*4096+((number-1)%bits)*256);raw=disk.read(256)
        return (s,g,b),raw,offset,address
    original,live,offset,address=read()
    debug('rm /release-me')
    deleted,retired,_,_=read()
    calls=0
    def invoke(before=original,raw=retired,ino=number,accept=False):
        nonlocal calls
        buffers=[C.create_string_buffer(v,len(v)) for v in before]
        rc=native(buffers[0],1024,sample.stat().st_size,ino,buffers[1],64,buffers[2],4096,raw,len(raw))
        after=tuple(b.raw for b in buffers);calls+=1
        assert (rc==0)==accept,(ino,rc)
        if not accept:assert after==before,'rejected release changed caller metadata'
        return after
    result=invoke(accept=True)
    # Independent expected bytes, including all checksum fields. Only the
    # superblock's tool-maintained timestamps may differ from debugfs rm.
    s,g,b=map(bytearray,original)
    bit=(number-1)%struct.unpack_from('<I',s,40)[0];b[bit//8]&=~(1<<(bit%8))
    free=struct.unpack_from('<H',g,14)[0]|(struct.unpack_from('<H',g,46)[0]<<16)
    struct.pack_into('<H',g,14,(free+1)&65535);struct.pack_into('<H',g,46,(free+1)>>16)
    struct.pack_into('<I',s,16,struct.unpack_from('<I',s,16)[0]+1)
    seed=crc(0xffffffff,bytes(s[104:120]),16)
    def sums(s,g,b):
        bits=struct.unpack_from('<I',s,40)[0]
        checksum=crc(seed,bytes(b),bits//8)
        struct.pack_into('<H',g,26,checksum&65535);struct.pack_into('<H',g,58,checksum>>16)
        struct.pack_into('<H',g,30,0)
        group=(number-1)//bits
        struct.pack_into('<H',g,30,crc(crc(seed,struct.pack('<I',group),4),bytes(g),64)&65535)
        struct.pack_into('<I',s,1020,crc(0xffffffff,bytes(s[:1020]),1020))
    sums(s,g,b)
    assert result==tuple(map(bytes,(s,g,b)))
    assert result[1:]==deleted[1:],'native release differs from Linux e2fsprogs'
    assert result[0][16:20]==deleted[0][16:20]
    invoke(result) # double release
    invoke(raw=live) # live inode cannot be freed
    for ino in (0,2,8,10,0xffffffff):invoke(ino=ino)
    for component,length in enumerate((1024,64,4096)):
        for i in range(length):
            bad=list(original);value=bytearray(bad[component]);value[i]^=1;bad[component]=bytes(value)
            invoke(tuple(bad))
    for i in range(256):
        raw=bytearray(retired);raw[i]^=1;invoke(raw=bytes(raw))
    # Valid checksums must not hide inconsistent allocation accounting.
    for field in ('group','total','padding','lazy'):
        s,g,b=map(bytearray,original)
        if field=='group':struct.pack_into('<H',g,14,0)
        if field=='total':struct.pack_into('<I',s,16,0)
        if field=='padding':
            if struct.unpack_from('<I',s,40)[0]==32768:continue
            b[-1]&=0x7f
        if field=='lazy':struct.pack_into('<H',g,18,struct.unpack_from('<H',g,18)[0]|1)
        sums(s,g,b);invoke(tuple(map(bytes,(s,g,b))))
    # Correct inode checksums do not permit freeing live references, data,
    # external xattrs, or an extent index which still owns tree blocks.
    def inode_sum(raw):
        struct.pack_into('<H',raw,124,0);struct.pack_into('<H',raw,130,0)
        checksum=crc(crc(seed,struct.pack('<I',number),4),bytes(raw[100:104]),4)
        checksum=crc(checksum,bytes(raw),256)
        struct.pack_into('<H',raw,124,checksum&65535);struct.pack_into('<H',raw,130,checksum>>16)
    for inode_offset,fmt,value in ((26,'H',1),(20,'I',0),(4,'I',1),(108,'I',1),
                             (28,'I',8),(116,'H',1),(104,'I',1),(118,'H',1),
                             (0,'H',0x21a4),(32,'I',0),(42,'H',1),(46,'H',1)):
        raw=bytearray(retired);struct.pack_into('<'+fmt,raw,inode_offset,value);inode_sum(raw)
        assert verify(original[0],1024,sample.stat().st_size,number,bytes(raw),256)==0
        invoke(raw=bytes(raw))
    # Substitute native output into the actual Linux-deleted file image and
    # require a clean filesystem, not merely matching individual counters.
    with sample.open('r+b') as disk:
        disk.seek(1024);disk.write(result[0]);disk.seek(offset);disk.write(result[1]);disk.seek(address*4096);disk.write(result[2])
    run=subprocess.run(['e2fsck','-fn',str(sample)],capture_output=True)
    sample.with_suffix('.fsck.log').write_bytes(run.stdout+run.stderr)
    assert run.returncode==0,run.stdout+run.stderr
    return calls

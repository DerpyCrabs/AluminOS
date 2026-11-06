# SPDX-License-Identifier: GPL-2.0-only
"""Join staged bitmap, extent and inode edits; e2fsprogs verifies the image.
This is a codec integration check, not a native journal/power-loss acceptance.
"""
import ctypes as C
import re
import shutil
import struct
import subprocess

def check(lib,image,crc):
    result=image.with_name('extent-growth.raw');shutil.copyfile(image,result)
    def debug(command):
        return subprocess.run(['debugfs','-R',command,str(result)],capture_output=True,check=True).stdout
    original=debug('cat /extent-probe')
    stat=debug('stat /extent-probe').decode();number=int(re.search(r'Inode: (\d+)',stat)[1])
    imap=debug('imap /extent-probe').decode()
    block,offset=re.search(r'located at block (\d+), offset 0x([0-9a-f]+)',imap).groups()
    inode_offset=int(block)*4096+int(offset,16)
    with result.open('rb') as disk:
        disk.seek(1024);sb=disk.read(1024);disk.seek(4096);gd=disk.read(64)
        bitmap_block=struct.unpack_from('<I',gd,0)[0]|(struct.unpack_from('<I',gd,32)[0]<<32)
        disk.seek(bitmap_block*4096);bitmap=disk.read(4096)
        disk.seek(inode_offset);raw=disk.read(256)
        root=raw[40:100]
        assert struct.unpack_from('<HH',root,2)==(1,4) and struct.unpack_from('<H',root,6)[0]==1
        leaf_block=struct.unpack_from('<I',root,16)[0]|(struct.unpack_from('<H',root,20)[0]<<32)
        disk.seek(leaf_block*4096);leaf=disk.read(4096)
    physical=next(i for i in range(32768) if not(bitmap[i//8]>>(i%8)&1))
    seed=crc(crc(crc(0xffffffff,sb[104:120],16),struct.pack('<I',number),4),raw[100:104],4)
    callback=C.CFUNCTYPE(C.c_int,C.c_void_p,C.c_uint64,C.c_uint32)
    valid=callback(lambda owner,block,count:int(block>=2 and block+count<=32768))
    native=C.CDLL(str(lib))
    bitmap_change=native.aluminos_ext4_bitmap_change
    bitmap_change.argtypes=[C.c_void_p,C.c_size_t,C.c_uint64,C.c_uint32,C.c_void_p,C.c_size_t,C.c_void_p,C.c_size_t,C.c_uint32,C.c_uint32,C.c_int,callback,C.c_void_p]
    insert=native.aluminos_ext4_extent_insert
    insert.argtypes=[C.c_void_p,C.c_size_t,C.c_uint32,C.c_uint64,C.c_uint32,C.c_uint32,C.c_uint64,C.c_uint32,C.c_int,callback,C.c_void_p]
    grow=native.aluminos_ext4_inode_grow
    grow.argtypes=[C.c_void_p,C.c_size_t,C.c_uint64,C.c_uint32,C.c_void_p,C.c_size_t,C.c_void_p,C.c_uint64,C.c_uint32,C.c_uint64,C.c_uint32,callback,C.c_void_p]
    buffers=[C.create_string_buffer(v,len(v)) for v in (sb,gd,bitmap,leaf,raw)]
    s,g,b,l,i=buffers;root=C.create_string_buffer(root,60)
    assert bitmap_change(s,1024,128*1024*1024,0,g,64,b,4096,physical,1,1,valid,None)==0
    assert insert(l,4096,0,1<<32,seed,17,physical,1,0,valid,None)==0
    cases=2
    for size,allocated,time,ns in [(0,1,200,0),(73728,0,200,0),(73728,65,200,0),(73728,1,1<<31,0),(73728,1,200,1000000000)]:
        before=i.raw
        assert grow(s,1024,128*1024*1024,number,i,256,root,size,allocated,time,ns,valid,None)!=0
        assert i.raw==before;cases+=1
    assert grow(s,1024,128*1024*1024,number,i,256,root,73728,1,200,123456789,valid,None)==0
    with result.open('r+b') as disk:
        for address,data in [(1024,s.raw),(4096,g.raw),(bitmap_block*4096,b.raw),(leaf_block*4096,l.raw),(inode_offset,i.raw),(physical*4096,b'Z'*4096)]:
            disk.seek(address);disk.write(data)
    check=subprocess.run(['e2fsck','-fn',str(result)],capture_output=True)
    result.with_suffix('.fsck.log').write_bytes(check.stdout+check.stderr)
    assert check.returncode==0,check.stdout+check.stderr
    assert debug('cat /extent-probe')==original+b'Z'*4096
    return cases+1

# SPDX-License-Identifier: GPL-2.0-only
"""Truncate real sparse extents using Linux mutation primitives.
Offline codec integration only; native journal power-cut tests are separate.
"""
import ctypes as C
import re
import shutil
import struct
import subprocess


def check(lib,image,crc):
    native=C.CDLL(str(lib));callback=C.CFUNCTYPE(C.c_int,C.c_void_p,C.c_uint64,C.c_uint32)
    valid=callback(lambda owner,block,count:int(block>=2 and block+count<=32768))
    shrink=native.aluminos_ext4_inode_shrink
    shrink.argtypes=[C.c_void_p,C.c_size_t,C.c_uint64,C.c_uint32,C.c_void_p,C.c_size_t,C.c_void_p,C.c_uint64,C.c_uint32,C.c_uint64,C.c_uint32,callback,C.c_void_p]
    trim=native.aluminos_ext4_extent_trim_last
    trim.argtypes=[C.c_void_p,C.c_size_t,C.c_uint32,C.c_uint64,C.c_uint32,C.c_uint32,callback,C.c_void_p,C.POINTER(C.c_uint64)]
    drop=native.aluminos_ext4_extent_drop_last_index
    drop.argtypes=[C.c_void_p,C.c_size_t,C.c_uint,C.c_uint32,C.c_uint64,C.c_uint32,C.c_uint64,callback,C.c_void_p]
    reset=native.aluminos_ext4_extent_reset_root;reset.argtypes=[C.c_void_p,C.c_size_t]
    bitmap_change=native.aluminos_ext4_bitmap_change
    bitmap_change.argtypes=[C.c_void_p,C.c_size_t,C.c_uint64,C.c_uint32,C.c_void_p,C.c_size_t,C.c_void_p,C.c_size_t,C.c_uint32,C.c_uint32,C.c_int,callback,C.c_void_p]
    def debug(path,command):return subprocess.run(['debugfs','-R',command,str(path)],capture_output=True,check=True).stdout
    original=debug(image,'cat /extent-probe');number=int(re.search(rb'Inode: (\d+)',debug(image,'stat /extent-probe'))[1])
    block,offset=re.search(rb'located at block (\d+), offset 0x([0-9a-f]+)',debug(image,'imap /extent-probe')).groups()
    inode_offset=int(block)*4096+int(offset,16)
    with image.open('rb') as disk:
        disk.seek(1024);sb=disk.read(1024);disk.seek(4096);gd=disk.read(64)
        bitmap_block=struct.unpack_from('<I',gd,0)[0]|(struct.unpack_from('<I',gd,32)[0]<<32)
        disk.seek(bitmap_block*4096);bitmap=disk.read(4096)
        disk.seek(inode_offset);raw=disk.read(256);root_bytes=raw[40:100]
        assert struct.unpack_from('<H',root_bytes,6)[0]==1
        leaf_block=struct.unpack_from('<I',root_bytes,16)[0]|(struct.unpack_from('<H',root_bytes,20)[0]<<32)
        disk.seek(leaf_block*4096);leaf=disk.read(4096)
    seed=crc(crc(crc(0xffffffff,sb[104:120],16),struct.pack('<I',number),4),raw[100:104],4)
    cases=0
    for size in (0,1,4096,4097,8192,9*4096+137,len(original)-1,len(original)):
        result=image.with_name('extent-shrink-'+str(size)+'.raw');shutil.copyfile(image,result)
        s,g,b,l,i,root=[C.create_string_buffer(v,len(v)) for v in (sb,gd,bitmap,leaf,raw,root_bytes)]
        released=0;keep=(size+4095)//4096
        while True:
            freed=(C.c_uint64*2)();rc=trim(l,4096,0,1<<32,seed,keep,valid,None,freed)
            assert rc>=0
            if not rc:break
            assert bitmap_change(s,1024,image.stat().st_size,0,g,64,b,4096,freed[0],freed[1],0,valid,None)==0
            released+=freed[1]
        leaf_empty=struct.unpack_from('<H',l.raw,2)[0]==0
        if leaf_empty:
            assert drop(root,60,1,0,1<<32,seed,leaf_block,valid,None)==2
            assert reset(root,60)==0
            assert bitmap_change(s,1024,image.stat().st_size,0,g,64,b,4096,leaf_block,1,0,valid,None)==0
            released+=1
        # Errors leave the old inode exact, even after private bitmap staging.
        for badsize,badfree,seconds,ns in ((len(original)+1,released,200,0),(size,0xffffffff,200,0),(size,released,1<<31,0),(size,released,200,1000000000)):
            before=i.raw;assert shrink(s,1024,image.stat().st_size,number,i,256,root,badsize,badfree,seconds,ns,valid,None)!=0
            assert i.raw==before;cases+=1
        assert shrink(s,1024,image.stat().st_size,number,i,256,root,size,released,200,123,valid,None)==0
        writes=[(1024,s.raw),(4096,g.raw),(bitmap_block*4096,b.raw),(inode_offset,i.raw)]
        if not leaf_empty:writes.append((leaf_block*4096,l.raw))
        # Zero the retained initialized block after EOF; sparse EOF needs no I/O.
        if size%4096:
            for n in range(struct.unpack_from('<H',l.raw,2)[0]):
                logical,length,hi,lo=struct.unpack_from('<IHHI',l.raw,12+n*12)
                if logical<=size//4096<logical+length:
                    address=(((hi<<32)|lo)+size//4096-logical)*4096
                    with result.open('rb') as disk:disk.seek(address);tail=disk.read(4096)
                    writes.append((address,tail[:size%4096]+bytes(4096-size%4096)))
        with result.open('r+b') as disk:
            for address,data in writes:disk.seek(address);disk.write(data)
        run=subprocess.run(['e2fsck','-fn',str(result)],capture_output=True)
        result.with_suffix('.fsck.log').write_bytes(run.stdout+run.stderr)
        assert run.returncode==0,run.stdout+run.stderr
        assert debug(result,'cat /extent-probe')==original[:size];cases+=1
    # Reset must not discard a nonempty root or accept a corrupt header.
    for at,value in ((2,1),(0,0),(6,6),(4,5)):
        candidate=bytearray(60);struct.pack_into('<HHHHI',candidate,0,0xf30a,0,4,1,0)
        struct.pack_into('<H',candidate,at,value);page=C.create_string_buffer(bytes(candidate),60)
        assert reset(page,60)!=0 and page.raw==bytes(candidate);cases+=1
    return cases

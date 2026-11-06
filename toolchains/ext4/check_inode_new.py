# SPDX-License-Identifier: GPL-2.0-only
"""Compare new inode serialization with debugfs and Linux checksum validation."""
import ctypes as C
import re
import shutil
import struct
import subprocess


def check(lib, image, crc):
    library=C.CDLL(str(lib))
    native=library.aluminos_ext4_inode_new
    native.argtypes=[C.c_void_p,C.c_size_t,C.c_uint64,C.c_uint32,C.c_void_p,C.c_size_t,C.c_uint16,C.c_uint32,C.c_uint32,C.c_uint32,C.c_uint64,C.c_uint32]
    native.restype=C.c_int
    sample=image.with_name('inode-new.raw');shutil.copyfile(image,sample)
    empty=image.with_name('inode-new-empty');empty.write_bytes(b'')
    def debug(command):
        result=subprocess.run(['debugfs','-w','-R',command,str(sample)],capture_output=True,check=True)
        with sample.with_suffix('.debug.log').open('ab') as log:log.write(result.stdout+result.stderr)
        return result.stdout
    number=int(re.search(rb'Allocated inode: (\d+)',debug('write '+str(empty)+' /new-inode'))[1])
    with sample.open('rb') as disk:
        disk.seek(1024);superblock=disk.read(1024);disk.seek(4096);gd=disk.read(64)
    table=struct.unpack_from('<I',gd,8)[0]|struct.unpack_from('<I',gd,40)[0]<<32
    offset=table*4096+(number-1)*256
    defaults=(0x81a4,0,0,1,123456789,987654321)
    calls=0
    def invoke(args=defaults,s=superblock,ino=number,length=256,accept=False):
        nonlocal calls
        before=b'\xa5'*256;output=C.create_string_buffer(before,256)
        rc=native(s,len(s),sample.stat().st_size,ino,output,length,*args);calls+=1
        assert (rc==0)==accept,(args,ino,rc)
        if not accept:assert output.raw==before
        return output.raw
    for args in [defaults,(0x81ff,0x12345678,0xfedcba98,0xffffffff,0,0),(0x8000,0xffffffff,65536,7,0x7fffffff,999999999)]:
        mode,uid,gid,generation,seconds,ns=args
        fields={'mode':'0'+format(mode,'o'),'uid':str(uid),'gid':str(gid),'generation':str(generation)}
        for name in ('atime','mtime','ctime','crtime'):
            fields[name]='@'+str(seconds);fields[name+'_extra']=str(ns<<2)
        for name,value in fields.items():debug('set_inode_field /new-inode '+name+' '+value)
        with sample.open('rb') as disk:disk.seek(offset);expected=disk.read(256)
        actual=invoke(args,accept=True)
        assert actual==expected,[(i,a,b) for i,(a,b) in enumerate(zip(actual,expected)) if a!=b][:16]
        with sample.open('r+b') as disk:disk.seek(offset);disk.write(actual)
        result=subprocess.run(['e2fsck','-fn',str(sample)],capture_output=True)
        with sample.with_suffix('.fsck.log').open('ab') as log:log.write(result.stdout+result.stderr)
        assert result.returncode==0,result.stdout+result.stderr
    for index,value in [(0,0x41ed),(0,0xa1ff),(0,0x89a4),(3,0),(4,1<<31),(5,1000000000)]:
        args=list(defaults);args[index]=value;invoke(tuple(args))
    for ino in (0,2,8,10,0xffffffff):invoke(ino=ino)
    for length in (0,128,255,257):invoke(length=length)
    for i in range(1024):
        bad=bytearray(superblock);bad[i]^=1;invoke(s=bytes(bad))
    # Rechecksummed policy fields still cannot request an impossible inode size.
    for extra in (33,132):
        bad=bytearray(superblock);struct.pack_into('<H',bad,350,extra)
        struct.pack_into('<I',bad,1020,crc(0xffffffff,bytes(bad[:1020]),1020))
        invoke(s=bytes(bad))
    return calls

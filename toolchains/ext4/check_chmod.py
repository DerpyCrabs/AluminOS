# SPDX-License-Identifier: GPL-2.0-only
"""Owner-only inode chmod staging, independent checksums and debugfs comparison."""
import ctypes as C
import re
import shutil
import struct
import subprocess


def check(lib, image, crc):
    library=C.CDLL(str(lib));fn=library.aluminos_ext4_inode_chmod
    fn.argtypes=[C.c_void_p,C.c_size_t,C.c_uint64,C.c_uint32,C.c_void_p,C.c_size_t,C.c_uint32,C.c_uint16,C.c_uint64,C.c_uint32]
    fn.restype=C.c_int
    sample=image.with_name('chmod.raw');shutil.copyfile(image,sample)
    empty=image.with_name('chmod-empty');empty.write_bytes(b'')
    def debug(command):
        result=subprocess.run(['debugfs','-w','-R',command,str(sample)],capture_output=True,check=True)
        with sample.with_suffix('.debug.log').open('ab') as log:log.write(result.stdout+result.stderr)
        return result.stdout
    number=int(re.search(rb'Allocated inode: (\d+)',debug('write '+str(empty)+' /permissions'))[1])
    with sample.open('rb') as f:
        f.seek(1024);sb=f.read(1024);f.seek(4096);gd=f.read(64)
    table=struct.unpack_from('<I',gd,8)[0]|struct.unpack_from('<I',gd,40)[0]<<32
    calls=0
    for ino,name in [(2,'/'),(number,'/permissions')]:
        offset=table*4096+(ino-1)*256
        # Exercise high UID halves, not only root or a low 16-bit identity.
        debug('set_inode_field '+name+' uid 305419896')
        with sample.open('rb') as f:f.seek(offset);original=f.read(256)
        def checksum(raw):
            struct.pack_into('<H',raw,124,0);struct.pack_into('<H',raw,130,0)
            seed=crc(crc(0xffffffff,sb[104:120],16),struct.pack('<I',ino),4)
            seed=crc(seed,bytes(raw[100:104]),4);value=crc(seed,bytes(raw),256)
            struct.pack_into('<H',raw,124,value&65535);struct.pack_into('<H',raw,130,value>>16)
            return raw
        def invoke(raw=original,mode=0o640,uid=305419896,seconds=123456789,ns=123,length=256,accept=True):
            nonlocal calls
            output=C.create_string_buffer(bytes(raw),256)
            rc=fn(sb,len(sb),sample.stat().st_size,ino,output,length,uid,mode,seconds,ns);calls+=1
            assert (rc==0)==accept,(ino,mode,uid,rc)
            if rc:assert output.raw==bytes(raw)
            return output.raw
        kind=struct.unpack_from('<H',original)[0]&0xf000
        for mode in range(0o1000):
            expected=bytearray(original)
            struct.pack_into('<H',expected,0,kind|mode)
            struct.pack_into('<I',expected,12,123456789);struct.pack_into('<I',expected,132,123<<2)
            assert invoke(mode=mode)==bytes(checksum(expected))
        for mode in [0,0o640,0o755]:
            actual=invoke(mode=mode)
            debug('set_inode_field '+name+' mode 0'+format(kind|mode,'o'))
            debug('set_inode_field '+name+' ctime @123456789')
            debug('set_inode_field '+name+' ctime_extra '+str(123<<2))
            with sample.open('rb') as f:f.seek(offset);expected=f.read(256)
            assert actual==expected
        for uid in [0,0x5678,305419897]:invoke(uid=uid,accept=False)
        for mode in [0o1000,0o2000,0o4000,0xffff]:invoke(mode=mode,accept=False)
        for args in [dict(seconds=1<<31),dict(ns=1000000000),dict(length=255)]:invoke(**args,accept=False)
        for index in range(256):
            raw=bytearray(original);raw[index]^=1;invoke(raw=raw,accept=False)
        for flag in [0x10,0x20]:
            raw=bytearray(original);struct.pack_into('<I',raw,32,struct.unpack_from('<I',raw,32)[0]|flag)
            invoke(raw=checksum(raw),accept=False)
    result=subprocess.run(['e2fsck','-fn',str(sample)],capture_output=True)
    sample.with_suffix('.fsck.log').write_bytes(result.stdout+result.stderr)
    assert result.returncode==0,result.stdout+result.stderr
    return calls

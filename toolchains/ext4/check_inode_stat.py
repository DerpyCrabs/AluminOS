# SPDX-License-Identifier: GPL-2.0-only
"""Native stat decoding: Linux-created inode, signed epochs and hostile checksums."""
import ctypes as C
import struct


def check(lib,image,crc):
    fn=C.CDLL(str(lib)).aluminos_ext4_inode_stat
    fn.argtypes=[C.c_void_p,C.c_size_t,C.c_uint64,C.c_uint32,C.c_void_p,C.c_size_t,C.POINTER(C.c_uint64)]
    snapshot=C.CDLL(str(lib)).aluminos_ext4_inode_snapshot
    snapshot.argtypes=fn.argtypes+[C.POINTER(C.c_uint32),C.c_void_p]
    tree_fn=C.CDLL(str(lib)).aluminos_ext4_inode_tree
    tree_fn.argtypes=fn.argtypes[:-1]+[C.POINTER(C.c_uint32),C.c_void_p]
    with image.open('rb') as disk:
        disk.seek(1024);sb=disk.read(1024);disk.seek(4096);gd=disk.read(64)
        table=struct.unpack_from('<I',gd,8)[0]|struct.unpack_from('<I',gd,40)[0]<<32
        disk.seek(table*4096+256);original=disk.read(256)
    cases=0
    def invoke(raw=original,s=sb,accept=True):
        nonlocal cases
        out=(C.c_uint64*16)(*[0xfeed]*16)
        rc=fn(s,len(s),image.stat().st_size,2,bytes(raw),len(raw),out);cases+=1
        assert (rc==0)==accept,(rc,accept)
        if rc:assert list(out)==[0xfeed]*16
        combined=(C.c_uint64*16)(*[0xfeed]*16);shape=(C.c_uint32*2)(0xfeed,0xfeed);root=(C.c_ubyte*60)(*[0xa5]*60)
        combined_rc=snapshot(s,len(s),image.stat().st_size,2,bytes(raw),len(raw),combined,shape,root)
        live=rc==0 and struct.unpack_from('<H',raw,26)[0]!=0 and struct.unpack_from('<I',raw,20)[0]==0
        assert (combined_rc==0)==live
        if live:
            old_shape=(C.c_uint32*2)();old_root=(C.c_ubyte*60)()
            assert tree_fn(s,len(s),image.stat().st_size,2,bytes(raw),len(raw),old_shape,old_root)==0
            assert list(combined)==list(out) and list(shape)==list(old_shape) and bytes(root)==bytes(old_root)
        else:
            assert list(combined)==[0xfeed]*16 and list(shape)==[0xfeed]*2 and bytes(root)==bytes([0xa5]*60)
        return list(out)
    values=invoke();assert values[:5]==[0x41ed,0,0,3,4096] and values[5]==8
    def checksum(raw):
        struct.pack_into('<H',raw,124,0);struct.pack_into('<H',raw,130,0)
        seed=crc(crc(0xffffffff,sb[104:120],16),struct.pack('<I',2),4)
        seed=crc(seed,bytes(raw[100:104]),4);value=crc(seed,bytes(raw),256)
        struct.pack_into('<H',raw,124,value&65535);struct.pack_into('<H',raw,130,value>>16)
        return raw
    raw=bytearray(original)
    for offset,fmt,value in [(2,'H',0x5678),(120,'H',0x1234),(24,'H',0xba98),(122,'H',0xfedc),(26,'H',0),(100,'I',42),(28,'I',123),(116,'H',1)]:struct.pack_into('<'+fmt,raw,offset,value)
    values=invoke(checksum(raw));assert values[1:4]==[0x12345678,0xfedcba98,0] and values[5:7]==[2**32+123,42]
    struct.pack_into('<I',raw,32,struct.unpack_from('<I',raw,32)[0]|(1<<18))
    assert invoke(checksum(raw))[5]==(2**32+123)*8
    for base in [0,0x7fffffff,0x80000000,0xffffffff]:
        for epoch in range(4):
            for ns in [0,123456789,999999999]:
                raw=bytearray(original)
                for offset,extra in [(8,140),(16,136),(12,132),(144,148)]:
                    struct.pack_into('<I',raw,offset,base);struct.pack_into('<I',raw,extra,(ns<<2)|epoch)
                values=invoke(checksum(raw));seconds=(base if base<2**31 else base-2**32)+epoch*2**32
                assert values[7:15]==[seconds%(2**64),ns]*4 and values[15]==1
    for offset in [132,136,140,148]:
        raw=bytearray(original);struct.pack_into('<I',raw,offset,1000000000<<2);invoke(checksum(raw),accept=False)
    raw=bytearray(original);struct.pack_into('<H',raw,128,4)
    for offset in [132,136,140,144,148]:struct.pack_into('<I',raw,offset,0xffffffff)
    values=invoke(checksum(raw));assert values[8]==values[10]==values[12]==0 and values[15]==0
    for i in range(256):
        raw=bytearray(original);raw[i]^=1;invoke(raw,accept=False)
    invoke(original[:255],accept=False)
    return cases

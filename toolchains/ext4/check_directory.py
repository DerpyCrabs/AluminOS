# SPDX-License-Identifier: GPL-2.0-only
import ctypes as C
import ctypes.util
import struct

def check(lib,image):
    crc=C.CDLL(ctypes.util.find_library('ext2fs')).ext2fs_crc32c_le
    crc.argtypes=[C.c_uint32,C.c_void_p,C.c_size_t];crc.restype=C.c_uint32
    with image.open('rb') as disk:
        disk.seek(1024);sb=disk.read(1024)
        disk.seek(4096);gd=disk.read(64)
        table=struct.unpack_from('<I',gd,8)[0]|(struct.unpack_from('<I',gd,40)[0]<<32)
        disk.seek(table*4096+256);inode=disk.read(256)
        assert struct.unpack_from('<H',inode,46)[0]==0
        physical=struct.unpack_from('<I',inode,60)[0]|(struct.unpack_from('<H',inode,58)[0]<<32)
        disk.seek(physical*4096);original=disk.read(4096)
    seed=crc(0xffffffff,sb[104:120],16)
    seed=crc(seed,struct.pack('<I',2),4);seed=crc(seed,inode[100:104],4)
    count=struct.unpack_from('<I',sb,0)[0]
    fn=C.CDLL(str(lib)).aluminos_ext4_directory_find
    fn.argtypes=[C.c_void_p,C.c_size_t,C.c_uint32,C.c_uint32,C.c_uint32,C.c_void_p,C.c_size_t,C.POINTER(C.c_uint32)]
    cases=0
    def test(data,name=b'extent-probe',expected=-22,number=None,flags=0):
        nonlocal cases
        out=C.c_uint32(0xfeed)
        result=fn(bytes(data),len(data),seed,count,flags,name,len(name),C.byref(out))
        assert result==expected,(result,expected,name)
        assert out.value==(number if result==0 else 0xfeed)
        cases+=1
    for name,number in [(b'.',2),(b'..',2),(b'lost+found',11),(b'extent-probe',12)]:test(original,name,0,number)
    test(original,b'absent',-2)
    for i in range(4096):
        data=bytearray(original);data[i]^=1;test(data)
    for flags in (0x1000,0x800,0x40000000,0x10000000):test(original,flags=flags,expected=-95)
    test(original[:4095])
    def checksum(data):
        struct.pack_into('<I',data,4092,crc(seed,bytes(data[:4084]),4084));return data
    # Correct checksum does not excuse corrupt directory records.
    for offset,fmt,value in [(4,'H',4),(4,'H',13),(4,'H',4096),(6,'B',255),(0,'I',count+1),(7,'B',8),(8,'B',0),(8,'B',47)]:
        data=bytearray(original);struct.pack_into('<'+fmt,data,offset,value);test(checksum(data))
    # Validate beyond an earlier successful match, not only until first hit.
    data=bytearray(original);struct.pack_into('<H',data,16,4);test(checksum(data),b'.')
    for name in (b'',b'a/b',b'a\0b',b'a'*256):test(original,name)
    return cases

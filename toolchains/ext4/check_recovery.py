# SPDX-License-Identifier: GPL-2.0-only
import ctypes as C
import ctypes.util
import struct

def check(lib):
    crc=C.CDLL(ctypes.util.find_library('ext2fs')).ext2fs_crc32c_le
    crc.argtypes=[C.c_uint32,C.c_void_p,C.c_size_t];crc.restype=C.c_uint32
    native=C.CDLL(str(lib))
    record=native.aluminos_jbd2_record_verify;data=native.aluminos_jbd2_data_verify
    for fn in (record,data):fn.argtypes=[C.c_void_p,C.c_size_t,C.c_uint32,C.c_uint32,C.c_uint32,C.c_uint32]
    seed=crc(0xffffffff,bytes(range(16)),16);sequence=0xfffffff9;cases=0
    def call(fn,buffer,features,a,b,expected=0):
        nonlocal cases
        # Linux helpers temporarily zero checksums; public inputs must not change.
        owned=C.create_string_buffer(bytes(buffer));before=owned.raw
        result=fn(owned,len(buffer),features,seed,a,b)
        assert result==expected,(result,expected,features,a,b)
        assert owned.raw==before;cases+=1
    for features in (8,16,9,17,10,18,11,19):
        for kind in (1,2,5):
            block=bytearray(4096);struct.pack_into('>III',block,0,0xc03b3998,kind,sequence)
            offset=16 if kind==2 else 4092
            struct.pack_into('>I',block,offset,crc(seed,bytes(block),4096))
            call(record,block,features,kind,sequence)
            call(record,block,features,kind,sequence-1,-22)
            for position in range(4096):
                changed=bytearray(block);changed[position]^=1
                call(record,changed,features,kind,sequence,-22 if position<12 else -74)
            call(record,block[:4095],features,kind,sequence,-22)
        payload=bytes((i*17+3)%256 for i in range(4096))
        checksum=crc(crc(seed,struct.pack('>I',sequence),4),payload,4096)
        if features&8:checksum&=65535
        call(data,payload,features,sequence,checksum)
        call(data,payload,features,sequence+1,checksum,-74)
        changed=bytearray(payload);changed[37]^=1;call(data,changed,features,sequence,checksum,-74)
    for features in (0,1,2,24,32,0x80000010):
        call(record,bytes(4096),features,1,sequence,-95)
        call(data,bytes(4096),features,sequence,0,-95)
    return cases

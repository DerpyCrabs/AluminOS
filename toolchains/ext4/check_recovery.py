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
    revoke=native.aluminos_jbd2_revoke_read
    revoke.argtypes=[C.c_void_p,C.c_size_t,C.c_uint32,C.c_uint32,C.c_uint32,C.c_uint64,C.POINTER(C.c_uint64),C.c_size_t,C.POINTER(C.c_size_t)]
    def revoked(features,values,end=None,capacity=None,expected=0,volume=1<<40):
        nonlocal cases
        width=8 if features&2 else 4
        block=bytearray(4096)
        struct.pack_into('>IIII',block,0,0xc03b3998,5,sequence,16+len(values)*width if end is None else end)
        for index,value in enumerate(values):struct.pack_into('>Q' if width==8 else '>I',block,16+index*width,value)
        struct.pack_into('>I',block,4092,crc(seed,bytes(block),4096))
        output=(C.c_uint64*1024)(*([0xfeed]*1024));count=C.c_size_t(777)
        result=revoke(bytes(block),4096,features,seed,sequence,volume,output,len(values) if capacity is None else capacity,C.byref(count))
        assert result==expected,(result,expected,features,end)
        if expected==0:
            assert count.value==len(values) and list(output[:count.value])==values
            assert all(n==0xfeed for n in output[count.value:])
        else:assert count.value==777 and all(n==0xfeed for n in output)
        cases+=1
    for features in (9,11,17,19):
        width=8 if features&2 else 4
        revoked(features,[])
        revoked(features,[1,27,27,123456])
        revoked(features,list(range(1,(4092-16)//width+1)))
        revoked(features,[1,2],capacity=1,expected=-28)
        revoked(features,[1,0],expected=-22)
        revoked(features,[1,100],volume=100,expected=-22)
        for end in (0,15,17,4093,4096,0xffffffff):revoked(features,[],end=end,capacity=1024,expected=-22)
    revoked(19,[0x100000001,0x123456789])
    descriptor=native.aluminos_jbd2_descriptor_read
    descriptor.argtypes=[C.c_void_p,C.c_size_t,C.c_uint32,C.c_uint32,C.c_uint32,C.c_void_p,C.c_uint64,C.POINTER(C.c_uint64),C.c_size_t,C.POINTER(C.c_size_t)]
    uuid=bytes(range(16))
    def tags(features,entries,capacity=None,expected=0,change=None):
        nonlocal cases
        block=bytearray(4096);struct.pack_into('>III',block,0,0xc03b3998,1,sequence)
        width=16 if features&16 else (14 if features&2 else 10)
        offset=12
        for dest,flags,checksum in entries:
            if features&16:struct.pack_into('>IIII',block,offset,dest&0xffffffff,flags,dest>>32,checksum)
            else:
                struct.pack_into('>IHH',block,offset,dest&0xffffffff,checksum,flags)
                if features&2:struct.pack_into('>I',block,offset+8,dest>>32)
            offset+=width
            if not flags&2:block[offset:offset+16]=uuid;offset+=16
        assert offset<=4092
        if change:change(block)
        struct.pack_into('>I',block,4092,crc(seed,bytes(block),4096))
        output=(C.c_uint64*1536)(*([0xfeed]*1536));count=C.c_size_t(777)
        result=descriptor(bytes(block),4096,features,seed,sequence,uuid,1<<40,output,len(entries) if capacity is None else capacity,C.byref(count))
        assert result==expected,(result,expected,features)
        if result==0:
            assert count.value==len(entries)
            assert list(output[:3*count.value])==[v for row in entries for v in row]
            assert all(v==0xfeed for v in output[3*count.value:])
        else:assert count.value==777 and all(v==0xfeed for v in output)
        cases+=1
    for features in (8,10,16,18):
        width=16 if features&16 else (14 if features&2 else 10)
        high=0x123456789 if features&2 else 23
        tags(features,[(high,8,123)])
        tags(features,[(1,0,321),(high,11,456)])
        tags(features,[(1,0,321),(high,11,456)],capacity=1,expected=-28)
        tags(features,[(1,10,123)],expected=-22)
        tags(features,[(0,8,123)],expected=-22)
        tags(features,[(1,12,123)],expected=-95)
        tags(features,[(1,8,123)],change=lambda b:b.__setitem__(12+width,255),expected=-22)
        tags(features,[(1,0,123)],capacity=512,expected=-22)
        max_tags=(4092-12-16)//width
        entries=[(i+1,0 if i==0 else 2,1) for i in range(max_tags)]
        entries[-1]=(max_tags,10,1);tags(features,entries)
    return cases

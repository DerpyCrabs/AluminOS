# SPDX-License-Identifier: GPL-2.0-only
import ctypes as C
import ctypes.util
import struct

def check(lib):
    crc=C.CDLL(ctypes.util.find_library('ext2fs')).ext2fs_crc32c_le
    crc.argtypes=[C.c_uint32,C.c_void_p,C.c_size_t];crc.restype=C.c_uint32
    uuid=bytes(range(16));seed=crc(0xffffffff,uuid,16)
    class Slot(C.Structure):_fields_=[('block',C.c_uint64),('sequence',C.c_uint32),('reserved',C.c_uint32)]
    class Block(C.Structure):_fields_=[('block',C.c_uint64),('data',C.c_ubyte*4096)]
    fn=C.CDLL(str(lib)).aluminos_jbd2_replay
    fn.argtypes=[C.c_void_p,C.c_size_t,C.POINTER(C.c_uint64),C.c_void_p,C.c_uint64,C.c_void_p,C.c_size_t,C.c_void_p,C.c_size_t,C.POINTER(C.c_size_t)]
    cases=0
    def header(kind,seq):
        b=bytearray(4096);struct.pack_into('>III',b,0,0xc03b3998,kind,seq);return b
    def signed(b,offset=4092):
        struct.pack_into('>I',b,offset,0);struct.pack_into('>I',b,offset,crc(seed,bytes(b),4096));return bytes(b)
    def commit(seq):
        b=header(2,seq);struct.pack_into('>Q',b,48,100);return signed(b,16)
    def revoke(seq,features,dest):
        b=header(5,seq);width=8 if features&2 else 4
        struct.pack_into('>I',b,12,16+width);struct.pack_into('>Q' if width==8 else '>I',b,16,dest);return signed(b)
    def transaction(seq,features,entries):
        b=header(1,seq);at=12;payloads=[]
        for index,(dest,payload,escape) in enumerate(entries):
            flags=(2 if index else 0)|(8 if index==len(entries)-1 else 0)|(1 if escape else 0)
            checksum=crc(crc(seed,struct.pack('>I',seq),4),payload,4096)
            if features&16:struct.pack_into('>IIII',b,at,dest&0xffffffff,flags,dest>>32,checksum);at+=16
            else:
                struct.pack_into('>IHH',b,at,dest&0xffffffff,checksum&65535,flags)
                if features&2:struct.pack_into('>I',b,at+8,dest>>32)
                at+=14 if features&2 else 10
            if not index:b[at:at+16]=uuid;at+=16
            payloads.append(payload)
        return [signed(b),*payloads,commit(seq)]
    def run(blocks,wanted,features,start=1,seq=7,error=0,capacity=8):
        nonlocal cases
        image=bytearray(1024*4096);position=start
        for block in blocks:
            image[position*4096:(position+1)*4096]=block;position+=1
            if position==1024:position=1
        config=(C.c_uint64*5)(1,start,seq,features,seed);slots=(Slot*32)();out=(Block*8)();count=C.c_size_t(777)
        result=fn(bytes(image),len(image),config,uuid,1<<40,slots,32,out,capacity,C.byref(count))
        assert result==error,(result,error,features)
        if not error:assert count.value==len(wanted) and {b.block:bytes(b.data) for b in out[:count.value]}==wanted
        else:assert count.value==777
        cases+=1
    a=b'A'*4096;b=b'B'*4096
    # Data resembling a record must not be interpreted as journal metadata.
    metadata_like=bytes(header(1,7))
    for features in (9,11,17,19):
        dest=0x100000123 if features&2 else 123
        run(transaction(7,features,[(0,a,False)]),{0:a},features)
        run(transaction(7,features,[(0,a,False)])+[revoke(8,features,0),commit(8)],{},features)
        run(transaction(7,features,[(0,a,False)])+[revoke(8,features,0),commit(8)]+transaction(9,features,[(0,b,False)]),{0:b},features)
        tx=transaction(7,features,[(dest,a,False)])
        run(tx,{dest:a},features)
        run(tx[:-1],{},features)
        run(tx,{dest:a},features,start=1022)
        run(transaction(7,features,[(dest,a,False),(124,metadata_like,False)]),{dest:a,124:metadata_like},features)
        run(tx+[revoke(8,features,dest),commit(8)],{},features)
        run(tx+[revoke(8,features,dest)],{dest:a},features)
        run(tx+[revoke(8,features,dest),commit(8)]+transaction(9,features,[(dest,b,False)]),{dest:b},features)
        run(tx+transaction(8,features,[(dest,b,False)]),{dest:b},features)
        corrupt=list(tx);corrupt[1]=b
        run(corrupt,None,features,error=-74)
        escaped=bytes(4)+a[4:]
        run(transaction(7,features,[(dest,escaped,True)]),{dest:struct.pack('>I',0xc03b3998)+a[4:]},features)
        run(transaction(7,features,[(dest,a,False),(124,b,False)]),None,features,error=-12,capacity=1)
        run(transaction(0xffffffff,features,[(dest,a,False)])+[revoke(0,features,dest),commit(0)],{},features,seq=0xffffffff)
    return cases

# SPDX-License-Identifier: GPL-2.0-only
import ctypes as C
import ctypes.util
import struct

def check(lib):
    crc=C.CDLL(ctypes.util.find_library('ext2fs')).ext2fs_crc32c_le
    crc.argtypes=[C.c_uint32,C.c_void_p,C.c_size_t];crc.restype=C.c_uint32
    fn=C.CDLL(str(lib)).aluminos_jbd2_scan
    fn.argtypes=[C.c_void_p,C.c_size_t,C.POINTER(C.c_uint64),C.POINTER(C.c_uint64)]
    uuid=bytes(range(16));seed=crc(0xffffffff,uuid,16);cases=0
    def record(kind,sequence,time=100):
        block=bytearray(4096);struct.pack_into('>III',block,0,0xc03b3998,kind,sequence)
        if kind==1:
            struct.pack_into('>IIII',block,12,123,8,0,456);block[28:44]=uuid
        elif kind==2:struct.pack_into('>Q',block,48,time)
        elif kind==5:struct.pack_into('>II',block,12,20,123)
        struct.pack_into('>I',block,16 if kind==2 else 4092,crc(seed,bytes(block),4096))
        return block
    def run(records,expected,start=1,sequence=7,error=0):
        nonlocal cases
        image=bytearray(1024*4096)
        for position,block in records.items():image[position*4096:(position+1)*4096]=block
        output=(C.c_uint64*4)(111,222,333,444);config=(C.c_uint64*5)(1,start,sequence,17,seed)
        result=fn(bytes(image),len(image),config,output)
        assert result==error,(result,error,list(output))
        assert list(output)==(expected if not error else [111,222,333,444]),list(output)
        cases+=1
    descriptor=record(1,7);commit=record(2,7)
    run({},[7,7,1,0])
    run({1:descriptor},[7,7,1,0])
    run({1:descriptor,3:commit},[7,8,4,0])
    run({1:descriptor,3:commit,4:record(2,8,200)},[7,9,5,0])
    run({1:record(5,7),2:commit},[7,8,3,0])
    run({1022:descriptor,1:commit},[7,8,2,0],start=1022)
    run({1:record(1,0xffffffff),3:record(2,0xffffffff)},[0xffffffff,0,4,0],sequence=0xffffffff)
    # Commit padding damage is accepted by Linux's partial-header verification.
    partial=bytearray(commit);partial[100]^=1
    run({1:descriptor,3:partial},[7,8,4,0])
    bad=bytearray(commit);bad[16]^=1
    run({1:descriptor,3:bad},[7,7,1,7])
    bad_desc=bytearray(descriptor);bad_desc[100]^=1
    run({1:bad_desc,3:commit},None,error=-74)
    stale=record(1,8);stale[100]^=1
    run({1:descriptor,3:commit,4:stale,6:record(2,8,50)},[7,8,4,0])
    run({1:descriptor,3:commit,4:stale,6:record(2,8,200)},None,error=-74)
    run({1:record(1,8)},[7,7,1,0])
    # No unbounded traversal of a ring with no unambiguous end.
    run({i:record(2,i+6) for i in range(1,1024)},None,error=-5)
    return cases

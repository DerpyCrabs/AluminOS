# SPDX-License-Identifier: GPL-2.0-only
"""Linux-generated transaction records, verified through the recovery boundary."""
import ctypes as C
import ctypes.util
import struct

def check(lib):
    native=C.CDLL(str(lib))
    crc=C.CDLL(ctypes.util.find_library('ext2fs')).ext2fs_crc32c_le
    crc.argtypes=[C.c_uint32,C.c_void_p,C.c_size_t];crc.restype=C.c_uint32
    class Block(C.Structure):_fields_=[('block',C.c_uint64),('data',C.c_ubyte*4096)]
    class Slot(C.Structure):_fields_=[('block',C.c_uint64),('sequence',C.c_uint32),('occupied',C.c_uint32)]
    encode=native.aluminos_jbd2_encode
    encode.argtypes=[C.c_uint32,C.c_uint32,C.c_void_p,C.c_uint64,C.c_void_p,C.c_size_t,C.c_uint64,C.c_uint32,C.c_void_p,C.c_size_t]
    replay=native.aluminos_jbd2_replay
    replay.argtypes=[C.c_void_p,C.c_size_t,C.POINTER(C.c_uint64),C.c_void_p,C.c_uint64,C.c_void_p,C.c_size_t,C.c_void_p,C.c_size_t,C.POINTER(C.c_size_t)]
    uuid=bytes(range(16));seed=crc(0xffffffff,uuid,16);cases=0
    for features in (9,11,17,19):
        for count in (1,2,64):
            blocks=(Block*count)()
            expected={}
            for i in range(count):
                dest=0 if i==0 else (1<<33)+i if features&2 else i+20
                payload=bytes((n+i)%251 for n in range(4096))
                if i%2==0:payload=struct.pack('>I',0xc03b3998)+payload[4:]
                blocks[i].block=dest;blocks[i].data[:]=payload;expected[dest]=payload
            before=bytes(blocks);length=(count+2)*4096
            output=C.create_string_buffer(length)
            for sequence in (7,0xffffffff):
                assert encode(features,sequence,uuid,1<<40,blocks,count,123456,987654321,output,length)==0
                assert bytes(blocks)==before
                encoded=bytes(output)
                # Independently verify checksum against libext2fs.
                for block,offset in [(encoded[:4096],4092),(encoded[-4096:],16)]:
                    b=bytearray(block);stored=struct.unpack_from('>I',b,offset)[0];b[offset:offset+4]=bytes(4)
                    assert stored==crc(seed,bytes(b),4096)
                assert struct.unpack_from('>QI',encoded,len(encoded)-4096+48)==(123456,987654321)
                for committed in (False,True):
                    journal=bytearray(1024*4096)
                    journal[4096:4096+length]=encoded
                    if not committed:journal[(count+2)*4096:(count+3)*4096]=bytes(4096)
                    config=(C.c_uint64*5)(1,1,sequence,features,seed);slots=(Slot*256)();result=(Block*64)();n=C.c_size_t(999)
                    assert replay(bytes(journal),len(journal),config,uuid,1<<40,slots,256,result,64,C.byref(n))==0
                    actual={b.block:bytes(b.data) for b in result[:n.value]}
                    assert actual==(expected if committed else {}),(features,count,sequence,committed)
                    cases+=1
    # Refused transactions must not partially publish output.
    blocks=(Block*2)();blocks[0].block=5;blocks[1].block=6
    output=C.create_string_buffer(b'X'*(4*4096),4*4096)
    for features,count,volume,nsec,length in [(0,2,100,0,16384),(17,0,100,0,8192),(17,65,100,0,67*4096),(17,2,6,0,16384),(17,2,100,1000000000,16384),(17,2,100,0,16383)]:
        assert encode(features,7,uuid,volume,blocks,count,1,nsec,output,length)!=0
        assert bytes(output)==b'X'*16384;cases+=1
    blocks[1].block=5
    assert encode(17,7,uuid,100,blocks,2,1,0,output,16384)!=0
    assert bytes(output)==b'X'*16384
    return cases+1

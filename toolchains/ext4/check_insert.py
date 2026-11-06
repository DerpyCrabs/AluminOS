# SPDX-License-Identifier: GPL-2.0-only
import ctypes as C
import struct

def check(lib,crc):
    callback=C.CFUNCTYPE(C.c_int,C.c_void_p,C.c_uint64,C.c_uint32)
    valid=callback(lambda owner,block,count:int(block>=100 and block+count<=1<<48))
    fn=C.CDLL(str(lib)).aluminos_ext4_extent_insert
    fn.argtypes=[C.c_void_p,C.c_size_t,C.c_uint32,C.c_uint64,C.c_uint32,C.c_uint32,C.c_uint64,C.c_uint32,C.c_int,callback,C.c_void_p]
    seed=12345;cases=0
    def node(size,entries):
        data=bytearray(size);maximum=(size-12)//12
        struct.pack_into('<HHHHI',data,0,0xf30a,len(entries),maximum,0,0)
        for i,(logical,physical,count,unwritten) in enumerate(entries):
            struct.pack_into('<IHHI',data,12+12*i,logical,count+(32768 if unwritten else 0),physical>>32,physical&0xffffffff)
        if size==4096:
            offset=12+12*maximum;struct.pack_into('<I',data,offset,crc(seed,bytes(data[:offset]),offset))
        return bytes(data)
    def decode(data):
        result=[]
        for i in range(struct.unpack_from('<H',data,2)[0]):
            logical,count,hi,lo=struct.unpack_from('<IHHI',data,12+12*i)
            result.append((logical,(hi<<32)|lo,count-32768 if count>32768 else count,int(count>32768)))
        return result
    def run(size,entries,new,expected=None,parent=0,limit=1<<32,accepted=True):
        nonlocal cases
        before=node(size,entries);buf=C.create_string_buffer(before,size)
        rc=fn(buf,size,parent,limit,seed,*new,valid,None);cases+=1
        assert (rc==0)==accepted,(rc,size,entries,new)
        if not accepted:assert buf.raw==before
        else:
            assert decode(buf.raw)==expected,(decode(buf.raw),expected)
            if size==4096:
                tail=12+12*((size-12)//12)
                assert struct.unpack_from('<I',buf.raw,tail)[0]==crc(seed,buf.raw[:tail],tail)
        return buf.raw
    for size in (60,4096):
        base=[(10,1000,2,0),(20,2000,2,0)]
        for logical,physical,expected in [
            (12,1002,[(10,1000,3,0),(20,2000,2,0)]),
            (19,1999,[(10,1000,2,0),(19,1999,3,0)]),
            (15,3000,[(10,1000,2,0),(15,3000,1,0),(20,2000,2,0)]),
            (25,3000,[(10,1000,2,0),(20,2000,2,0),(25,3000,1,0)])]:
            run(size,base,(logical,physical,1,0),expected,parent=10 if size==4096 else 0)
        for new in [(11,3000,2,0),(9,3000,2,0),(19,3000,2,0),(15,1001,1,0),(30,2001,2,0),(30,3000,0,0),(30,3000,32769,0),(30,3000,32768,1),(0xffffffff,3000,2,0),(0xffffffff,3000,1,0),(15,1<<48,1,0)]:
            run(size,base,new,accepted=False,parent=10 if size==4096 else 0)
        run(size,base,(30,3000,1,0),accepted=False,limit=30,parent=10 if size==4096 else 0)
        # Filling a logical+physical gap merges both neighbors using Linux code.
        run(size,[(10,1000,2,0),(14,1004,2,0)],(12,1002,2,0),[(10,1000,6,0)],parent=10 if size==4096 else 0)
        run(size,[(10,1000,2,1)],(12,1002,2,1),[(10,1000,4,1)],parent=10 if size==4096 else 0)
        run(size,[(10,1000,2,1)],(12,1002,2,0),[(10,1000,2,1),(12,1002,2,0)],parent=10 if size==4096 else 0)
    run(60,[],(0,1000,32768,0),[(0,1000,32768,0)])
    run(60,[(10,1000,2,0)],(8,998,2,0),[(8,998,4,0)])
    run(4096,[(10,1000,2,0)],(8,998,2,0),accepted=False,parent=10)
    full=[(i*4,1000+i*4,2,0) for i in range(4)]
    run(60,full,(2,1002,2,0),[(0,1000,6,0),*full[2:]])
    run(60,full,(20,4000,1,0),accepted=False)
    # Corrupted external nodes must never be rewritten with a fresh checksum.
    before=node(4096,[(10,1000,2,0)])
    for offset in range(4096):
        bad=bytearray(before);bad[offset]^=1;buf=C.create_string_buffer(bytes(bad),4096)
        rc=fn(buf,4096,10,1<<32,seed,12,1002,1,0,valid,None);cases+=1
        assert rc!=0 and buf.raw==bytes(bad)
    grow=C.CDLL(str(lib)).aluminos_ext4_extent_grow_root
    grow.argtypes=[C.c_void_p,C.c_size_t,C.c_void_p,C.c_size_t,C.c_uint64,C.c_uint32,callback,C.c_void_p]
    for physical,accepted in [(5000,True),(1001,False),(99,False),(1<<48,False)]:
        before=node(60,full);root=C.create_string_buffer(before,60);leaf=C.create_string_buffer(b'?'*4096,4096)
        rc=grow(root,60,leaf,4096,physical,seed,valid,None);cases+=1
        assert (rc==0)==accepted
        if not accepted:assert root.raw==before and leaf.raw==b'?'*4096
        else:
            assert struct.unpack_from('<HHH',root.raw,2)==(1,4,1)
            assert struct.unpack_from('<I',root.raw,16)[0]==physical
            assert decode(leaf.raw)==full
            tail=12+12*((4096-12)//12)
            assert struct.unpack_from('<I',leaf.raw,tail)[0]==crc(seed,leaf.raw[:tail],tail)
            # The newly allocated leaf has room for a nonmergeable fifth extent.
            assert fn(leaf,4096,0,1<<32,seed,20,4000,1,0,valid,None)==0
            assert decode(leaf.raw)==full+[(20,4000,1,0)]
    branch=C.CDLL(str(lib)).aluminos_ext4_extent_branch
    branch.argtypes=[C.c_void_p,C.c_size_t,C.c_void_p,C.c_size_t,C.c_uint64,C.c_void_p,C.c_size_t,C.c_uint64,C.c_uint32,C.c_uint32,C.c_uint32,C.c_uint64,C.c_uint32,callback,C.c_void_p]
    full_leaf=node(4096,[(i*4,1000+i*4,2,0) for i in range(340)])
    index=bytearray(60);struct.pack_into('<HHHHI',index,0,0xf30a,1,4,1,0);struct.pack_into('<IIHH',index,12,0,5000,0,0)
    for new_block,physical,logical,old_block,accepted in [(6000,7000,1400,5000,True),(5000,7000,1400,5000,False),(1001,7000,1400,5000,False),(6000,5000,1400,5000,False),(6000,1001,1400,5000,False),(6000,6000,1400,5000,False),(6000,7000,1356,5000,False),(6000,7000,1400,5001,False)]:
        root=C.create_string_buffer(bytes(index),60);leaf=C.create_string_buffer(b'?'*4096,4096)
        rc=branch(root,60,full_leaf,4096,old_block,leaf,4096,new_block,seed,0,logical,physical,1,valid,None);cases+=1
        assert (rc==0)==accepted,(rc,new_block,physical,logical,old_block)
        if not accepted:assert root.raw==bytes(index) and leaf.raw==b'?'*4096
        else:
            assert struct.unpack_from('<H',root.raw,2)[0]==2
            assert struct.unpack_from('<IIH',root.raw,24)==(1400,6000,0)
            assert decode(leaf.raw)==[(1400,7000,1,0)]
            tail=12+12*((4096-12)//12)
            assert struct.unpack_from('<I',leaf.raw,tail)[0]==crc(seed,leaf.raw[:tail],tail)
    # Relocating an index root preserves every child and adds a tree level.
    for depth in range(1,5):
        index=bytearray(60);struct.pack_into('<HHHHI',index,0,0xf30a,4,4,depth,0)
        for i in range(4):struct.pack_into('<IIHH',index,12+12*i,i*1400,5000+i,0,0)
        for block,accepted in [(6000,True),(5002,False)]:
            root=C.create_string_buffer(bytes(index),60);page=C.create_string_buffer(b'?'*4096,4096)
            rc=grow(root,60,page,4096,block,seed,valid,None);cases+=1
            assert (rc==0)==accepted
            if not accepted:assert root.raw==bytes(index) and page.raw==b'?'*4096
            else:
                assert struct.unpack_from('<HHH',root.raw,2)==(1,4,depth+1)
                assert page.raw[12:60]==bytes(index[12:60])
                assert struct.unpack_from('<HHH',page.raw,2)==(4,340,depth)
                assert struct.unpack_from('<I',page.raw,4092)[0]==crc(seed,page.raw[:4092],4092)
                if depth==1:
                    old=node(4096,[(4200+i*4,1000+i*4,2,0) for i in range(340)])
                    new=C.create_string_buffer(b'?'*4096,4096)
                    before=page.raw
                    assert branch(page,4096,old,4096,5003,new,4096,6001,seed,0,5600,7000,1,valid,None)==0
                    cases+=1
                    assert struct.unpack_from('<H',page.raw,2)[0]==5
                    assert struct.unpack_from('<IIH',page.raw,60)==(5600,6001,0)
                    assert struct.unpack_from('<I',page.raw,4092)[0]==crc(seed,page.raw[:4092],4092)
                    # Corrupt external index checksum: neither output changes.
                    bad=bytearray(before);bad[4092]^=1;page=C.create_string_buffer(bytes(bad),4096)
                    new=C.create_string_buffer(b'?'*4096,4096)
                    assert branch(page,4096,old,4096,5003,new,4096,6001,seed,0,5600,7000,1,valid,None)!=0
                    assert page.raw==bytes(bad) and new.raw==b'?'*4096;cases+=1
    return cases

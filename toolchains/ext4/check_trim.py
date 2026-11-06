# SPDX-License-Identifier: GPL-2.0-only
"""Independent extent-map oracle for Linux right-edge removal fragments."""
import ctypes as C
import struct


def check(lib,crc):
    native=C.CDLL(str(lib));callback=C.CFUNCTYPE(C.c_int,C.c_void_p,C.c_uint64,C.c_uint32)
    valid=callback(lambda owner,block,count:int(block>=100 and block+count<=1<<48))
    trim=native.aluminos_ext4_extent_trim_last
    trim.argtypes=[C.c_void_p,C.c_size_t,C.c_uint32,C.c_uint64,C.c_uint32,C.c_uint32,callback,C.c_void_p,C.POINTER(C.c_uint64)]
    drop=native.aluminos_ext4_extent_drop_last_index
    drop.argtypes=[C.c_void_p,C.c_size_t,C.c_uint,C.c_uint32,C.c_uint64,C.c_uint32,C.c_uint64,callback,C.c_void_p]
    seed=12345;cases=0
    def sign(data):
        if len(data)==4096:
            tail=12+12*struct.unpack_from('<H',data,4)[0]
            struct.pack_into('<I',data,tail,crc(seed,bytes(data[:tail]),tail))
    def node(size,entries,depth=0):
        data=bytearray(size);struct.pack_into('<HHHHI',data,0,0xf30a,len(entries),(size-12)//12,depth,0)
        for i,(logical,physical,length,unwritten) in enumerate(entries):
            if depth:struct.pack_into('<IIHH',data,12+12*i,logical,physical&0xffffffff,physical>>32,0)
            else:struct.pack_into('<IHHI',data,12+12*i,logical,length+(32768 if unwritten else 0),physical>>32,physical&0xffffffff)
        sign(data);return bytes(data)
    def decode(data):
        entries=[]
        for i in range(struct.unpack_from('<H',data,2)[0]):
            start,n,hi,lo=struct.unpack_from('<IHHI',data,12+12*i)
            entries.append((start,(hi<<32)|lo,n-32768 if n>32768 else n,int(n>32768)))
        return entries
    def run(before,keep,parent=0,limit=1<<32,accepted=True):
        nonlocal cases
        page=C.create_string_buffer(before,len(before));out=(C.c_uint64*2)(123,456)
        rc=trim(page,len(before),parent,limit,seed,keep,valid,None,out);cases+=1
        assert (rc>=0)==accepted,(rc,keep,parent,limit)
        if not accepted:
            assert page.raw==before and list(out)==[123,456];return
        entries=decode(before);expected=list(entries);freed=[0,0]
        if entries:
            start,block,n,unwritten=entries[-1]
            if start+n>keep:
                remain=max(0,keep-start);freed=[block+remain,n-remain]
                if remain:expected[-1]=(start,block,remain,unwritten)
                else:expected.pop()
        assert rc==int(bool(freed[1])) and list(out)==freed
        assert decode(page.raw)==expected
        if len(before)==4096:
            signed=bytearray(page.raw);sign(signed);assert page.raw==bytes(signed)
        if not freed[1]:assert page.raw==before
        return page.raw,freed
    for size in (60,4096):
        for entries in ([],[(10,1000,9,0)],[(10,1000,9,1)],
                        [(0,1000,32768,0)],[(0,1000,32767,1)],
                        [(10,1000,3,0),(20,2000,5,1),(30,3000,7,0)],
                        [(0xfffffffd,(1<<48)-2,1,0)]):
            parent=entries[0][0] if entries and size==4096 else 0
            for keep in (0,1,9,10,11,19,20,21,29,30,31,36,37,38,32766,32767,32768,0xfffffffd,0xfffffffe,0xffffffff):
                run(node(size,entries),keep,parent)
        # Remove every entry from a full leaf, collecting exactly the old
        # physical allocation set, with no duplication or lost blocks.
        entries=[(i*4,1000+i*8,3,i%2) for i in range((size-12)//12)]
        before=node(size,entries);removed=[]
        for _ in entries:
            before,freed=run(before,0);removed.extend(range(freed[0],sum(freed)))
        assert sorted(removed)==[p+j for _,p,n,_ in entries for j in range(n)]
        assert len(removed)==len(set(removed))
        run(node(size,[(10,1000,3,0),(20,1002,3,1)]),0,parent=10 if size==4096 else 0,accepted=False)
        run(node(size,[(10,1000,3,0)]),0,parent=10 if size==4096 else 0,limit=12,accepted=False)
    before=node(4096,[(10,1000,3,0)])
    for i in range(4096):
        bad=bytearray(before);bad[i]^=1;run(bytes(bad),0,parent=10,accepted=False)
    def remove(before,depth,child,parent=0,limit=1<<32,accepted=True):
        nonlocal cases
        page=C.create_string_buffer(before,len(before))
        rc=drop(page,len(before),depth,parent,limit,seed,child,valid,None);cases+=1
        assert (rc>0)==accepted,(rc,depth,child)
        if not accepted:assert page.raw==before;return
        n=struct.unpack_from('<H',before,2)[0]
        assert rc==(2 if n==1 else 1)
        assert struct.unpack_from('<H',page.raw,2)[0]==n-1
        assert page.raw[12:12+12*(n-1)]==before[12:12+12*(n-1)]
        if len(before)==4096:
            signed=bytearray(page.raw);sign(signed);assert page.raw==bytes(signed)
        return page.raw
    for size in (60,4096):
        for depth in range(1,6 if size==60 else 5):
            entries=[(i*10,1000+i,0,0) for i in range((size-12)//12)]
            before=node(size,entries,depth)
            remove(before,depth,999,accepted=False)
            remove(before,depth,entries[-1][1],limit=entries[-1][0],accepted=False)
            for _,child,_,_ in reversed(entries):before=remove(before,depth,child)
            remove(before,depth,1000,accepted=False) # cannot prune an empty index twice
        duplicate=node(size,[(0,1000,0,0),(10,1000,0,0)],1)
        remove(duplicate,1,1000,accepted=False)
    before=node(4096,[(0,1000,0,0),(10,2000,0,0)],1)
    for i in range(4096):
        bad=bytearray(before);bad[i]^=1;remove(bytes(bad),1,2000,accepted=False)
    return cases

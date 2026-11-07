# SPDX-License-Identifier: GPL-2.0-only
import ctypes as C
import struct
import subprocess
import re

def check(lib,superblock,root_inode,crc,image):
    valid_type=C.CFUNCTYPE(C.c_int,C.c_void_p,C.c_uint64,C.c_uint32)
    @valid_type
    def valid(owner,block,count):
        return int(block>=2 and count>0 and block+count<=32768)
    fn=C.CDLL(str(lib)).aluminos_ext4_extent_step
    fn.argtypes=[C.c_void_p,C.c_size_t,C.c_uint,C.c_uint,C.c_uint32,C.c_uint32,C.c_uint32,valid_type,C.c_void_p,C.POINTER(C.c_uint64)]
    cases=0
    def test(node,root,depth,logical,kind,parent=0,seed=0,expected=None):
        nonlocal cases
        out=(C.c_uint64*3)(111,222,333)
        result=fn(bytes(node),len(node),root,depth,parent,logical,seed,valid,None,out)
        assert result==kind,(result,kind,logical)
        if result<0: assert list(out)==[111,222,333]
        if expected is not None: assert list(out)==expected
        cases+=1
    # Real mkfs root directory extent.
    test(root_inode[40:100],0,0,0,1)
    def node(size,depth,entries):
        b=bytearray(size); struct.pack_into('<HHHHI',b,0,0xf30a,len(entries),(size-12)//12,depth,0)
        for i,entry in enumerate(entries): struct.pack_into('<IHHI',b,12+i*12,*entry)
        return b
    leaf=node(60,0,[(0,2,0,100),(4,0x8003,0,200),(10,1,0,300)])
    for logical,kind,expected in [(0,1,[100,0,2]),(1,1,[101,0,2]),(2,0,[0,2,4]),(4,3,[200,4,3]),(6,3,[202,4,3]),(7,0,[0,7,10]),(10,1,[300,10,1]),(11,0,[0,11,1<<32])]:
        test(leaf,0,0,logical,kind,expected=expected)
    test(node(60,0,[]),0,0,7,0,expected=[0,7,1<<32])
    test(node(60,0,[(4,1,0,100)]),0,0,0,0,expected=[0,0,4])
    for offset,fmt,value in [(0,'H',0),(2,'H',5),(4,'H',5),(6,'H',1),(16,'H',0),(20,'I',32768),(24,'I',1)]:
        bad=bytearray(leaf); struct.pack_into('<'+fmt,bad,offset,value); test(bad,0,0,0,-22)
    bound=C.CDLL(str(lib)).aluminos_ext4_extent_limit
    bound.argtypes=[C.c_void_p,C.c_size_t,C.c_uint64]
    assert bound(bytes(leaf),60,11)==0
    assert bound(bytes(leaf),60,10)!=0
    # Root index selects an external leaf; field encoding for index differs.
    index=node(60,1,[(4,500,0,0)])
    test(index,1,1,4,2,expected=[500,4,1<<32])
    external=node(4096,0,[(4,2,0,100)])
    seed=12345
    offset=12+12*((4096-12)//12)
    struct.pack_into('<I',external,offset,crc(seed,bytes(external),offset))
    test(external,1,0,5,1,parent=4,seed=seed,expected=[101,4,2])
    test(external,1,0,5,-22,parent=3,seed=seed)
    for pos in (0,12,20,offset):
        bad=bytearray(external); bad[pos]^=1; test(bad,1,0,5,-22,parent=4,seed=seed)
    test(index,6,1,4,-22)
    # Build a real sparse file whose nine disjoint logical ranges force an
    # external extent leaf. debugfs and e2fsck remain independent disk oracles.
    content=b''.join(bytes([65+i])*4096 if i%2==0 else bytes(4096) for i in range(17))
    payload=image.parent/'extent-input.bin'; payload.write_bytes(content)
    log=subprocess.run(['debugfs','-w','-R',f'write {payload} /extent-probe',str(image)],capture_output=True,check=True)
    (image.parent/'extent-write.log').write_bytes(log.stdout+log.stderr)
    stat=subprocess.run(['debugfs','-R','stat /extent-probe',str(image)],capture_output=True,check=True)
    (image.parent/'extent-stat.log').write_bytes(stat.stdout+stat.stderr)
    number=int(re.search(rb'Inode:\s+(\d+)',stat.stdout)[1])
    per_group=struct.unpack_from('<I',superblock,40)[0]
    group_number=(number-1)//per_group
    group=C.CDLL(str(lib)).aluminos_ext4_group
    group.argtypes=[C.c_void_p,C.c_size_t,C.c_uint64,C.c_uint32,C.c_void_p,C.c_size_t,C.POINTER(C.c_uint64)]
    inode_check=C.CDLL(str(lib)).aluminos_ext4_inode
    inode_check.argtypes=[C.c_void_p,C.c_size_t,C.c_uint64,C.c_uint32,C.c_void_p,C.c_size_t]
    with image.open('rb') as disk:
        # debugfs updated the superblock checksum and allocation counts.
        disk.seek(1024); superblock=disk.read(1024)
        disk.seek(4096+group_number*64); descriptor=disk.read(64)
        table=C.c_uint64()
        assert group(superblock,1024,128*1024*1024,group_number,descriptor,64,C.byref(table))==0
        disk.seek(table.value*4096+((number-1)%per_group)*256); raw=disk.read(256)
        assert inode_check(superblock,1024,128*1024*1024,number,raw,256)==0
        root=raw[40:100]; root_depth=struct.unpack_from('<H',root,6)[0]
        assert root_depth>0,'fixture must exercise external extent blocks'
        seed=crc(0xffffffff,superblock[104:120],16)
        seed=crc(seed,struct.pack('<I',number),4)
        seed=crc(seed,raw[100:104],4)
        result=bytearray()
        for logical in range(17):
            node_bytes=root; depth=root_depth; parent=0
            while True:
                out=(C.c_uint64*3)()
                kind=fn(node_bytes,len(node_bytes),root_depth,depth,parent,logical,seed,valid,None,out)
                assert kind>=0,(logical,depth,kind)
                if kind==2:
                    assert depth>0
                    disk.seek(out[0]*4096); node_bytes=disk.read(4096)
                    parent=out[1]; depth-=1
                    continue
                if kind==1:
                    disk.seek(out[0]*4096); result+=disk.read(4096)
                else:
                    assert kind in (0,3)
                    result+=bytes(4096)
                break
            cases+=1
        assert bytes(result)==content
    (image.parent/'extent-readback.bin').write_bytes(result)
    return cases

# SPDX-License-Identifier: GPL-2.0-only
import ctypes as C
import ctypes.util
import struct
import shutil
import subprocess
import re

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
    for flags in (0x800,0x40000000,0x10000000):test(original,flags=flags,expected=-95)
    # EXT4_INDEX_FL (0x1000) allows read-only lookup on checksummed leaves, dx_root, and dx_node.
    test(original,b'extent-probe',0,12,flags=0x1000)
    dx_root=bytearray(4096)
    struct.pack_into('<IHBB',dx_root,0,2,12,1,2);dx_root[8:9]=b'.'
    struct.pack_into('<IHBB',dx_root,12,2,4084,2,2);dx_root[20:22]=b'..'
    struct.pack_into('<IBBBB',dx_root,24,0,1,8,0,0)
    struct.pack_into('<HH',dx_root,32,507,1)
    dx_csum=crc(seed,bytes(dx_root[:40]),40);dx_csum=crc(dx_csum,b'\x00'*8,8)
    struct.pack_into('<II',dx_root,32+507*8,0,dx_csum)
    test(dx_root,b'.',0,2,flags=0x1000)
    test(dx_root,b'..',0,2,flags=0x1000)
    test(dx_root,b'extent-probe',-2,flags=0x1000)
    # Also verify Linux make_indexed_dir dx_root with non-zero dt_reserved (0xde00000c).
    dx_root_res=bytearray(dx_root)
    dx_res_csum=crc(seed,bytes(dx_root_res[:40]),40)
    dx_res_csum=crc(dx_res_csum,struct.pack('<II',0xde00000c,0),8)
    struct.pack_into('<II',dx_root_res,32+507*8,0xde00000c,dx_res_csum)
    test(dx_root_res,b'.',0,2,flags=0x1000)
    bad_dx=bytearray(dx_root);bad_dx[4095]^=1;test(bad_dx,b'.',-22,flags=0x1000)
    dx_node=bytearray(4096)
    struct.pack_into('<IHBB',dx_node,0,0,0xffff,0,0)
    struct.pack_into('<HH',dx_node,8,510,1)
    node_csum=crc(seed,bytes(dx_node[:16]),16);node_csum=crc(node_csum,b'\x00'*8,8)
    struct.pack_into('<II',dx_node,8+510*8,0,node_csum)
    test(dx_node,b'extent-probe',-2,flags=0x1000)
    bad_node=bytearray(dx_node);bad_node[4095]^=1;test(bad_node,b'extent-probe',-22,flags=0x1000)
    test(original[:4095])
    def checksum(data):
        struct.pack_into('<I',data,4092,crc(seed,bytes(data[:4084]),4084));return data
    # Correct checksum does not excuse corrupt directory records.
    for offset,fmt,value in [(4,'H',4),(4,'H',13),(4,'H',4096),(6,'B',255),(0,'I',count+1),(7,'B',8),(8,'B',0),(8,'B',47)]:
        data=bytearray(original);struct.pack_into('<'+fmt,data,offset,value);test(checksum(data))
    # Validate beyond an earlier successful match, not only until first hit.
    data=bytearray(original);struct.pack_into('<H',data,16,4);test(checksum(data),b'.')
    for name in (b'',b'a/b',b'a\0b',b'a'*256):test(original,name)
    change=C.CDLL(str(lib)).aluminos_ext4_directory_change
    change.argtypes=[C.c_void_p,C.c_size_t,C.c_uint32,C.c_uint32,C.c_uint32,C.c_void_p,C.c_size_t,C.c_uint32,C.c_uint16,C.c_int]
    def mutate(data,name,number=12,mode=0o100644,insert=1,expected=0,flags=0):
        nonlocal cases
        buf=C.create_string_buffer(bytes(data),len(data))
        rc=change(buf,len(data),seed,count,flags,name,len(name),number,mode,insert);cases+=1
        assert rc==expected,(rc,expected,name)
        if rc:assert buf.raw==bytes(data),'rejected mutation changed caller buffer'
        return buf.raw
    for name in (b'.',b'..',b'',b'a/b',b'a\0b',b'a'*256):mutate(original,name,expected=-22)
    mutate(original,b'extent-probe',expected=-17)
    mutate(original,b'absent',insert=0,expected=-2)
    mutate(original,b'extent-probe',number=13,insert=0,expected=-22)
    mutate(original,b'extent-probe',mode=0o040755,insert=0,expected=-22)
    mutate(original,b'new',number=count+1,expected=-22)
    mutate(original,b'new',mode=0o020600,expected=-95)
    for flags in (0x1000,0x800,0x40000000,0x10000000):mutate(original,b'new',flags=flags,expected=-95)
    for i in range(4096):
        bad=bytearray(original);bad[i]^=1;mutate(bad,b'new',expected=-22)
    changed=mutate(original,b'new-name');test(changed,b'new-name',0,12)
    changed=mutate(changed,b'new-name',insert=0);test(changed,b'new-name',-2)
    # Fill slack until genuinely full, and free/reuse every inserted slot.
    page=original;names=[]
    for i in range(30):
        name=(f'{i:03d}-'.encode()+b'x'*251)
        buf=C.create_string_buffer(page,4096)
        rc=change(buf,4096,seed,count,0,name,len(name),12,0o100644,1);cases+=1
        if rc==-28:
            assert buf.raw==page;break
        assert rc==0;page=buf.raw;names.append(name)
    else:raise AssertionError('directory never filled')
    assert len(names)>10
    for name in reversed(names):page=mutate(page,name,insert=0)
    test(page,b'extent-probe',0,12)
    # A private two-step rename is installed only after both mutations succeed.
    renamed=mutate(original,b'extent-probe',insert=0)
    renamed=mutate(renamed,b'renamed-file')
    test(renamed,b'extent-probe',-2);test(renamed,b'renamed-file',0,12)
    output=image.with_name('directory-rename.raw');shutil.copyfile(image,output)
    with output.open('r+b') as disk:disk.seek(physical*4096);disk.write(renamed)
    result=subprocess.run(['e2fsck','-fn',str(output)],capture_output=True)
    output.with_suffix('.fsck.log').write_bytes(result.stdout+result.stderr)
    assert result.returncode==0,result.stdout+result.stderr
    before=subprocess.run(['debugfs','-R','cat /extent-probe',str(image)],capture_output=True,check=True)
    after=subprocess.run(['debugfs','-R','cat /renamed-file',str(output)],capture_output=True,check=True)
    assert before.stdout==after.stdout and len(after.stdout)>0
    # Independently allocated directories from e2fsprogs establish the exact
    # initial block bytes, including slack clearing, dot entries and checksum.
    fresh=C.CDLL(str(lib)).aluminos_ext4_directory_new
    fresh.argtypes=[C.c_void_p,C.c_size_t,C.c_uint32,C.c_uint32,C.c_uint32,C.c_uint32]
    sample=image.with_name('directory-new.raw');shutil.copyfile(image,sample)
    def debug(command):
        result=subprocess.run(['debugfs','-w','-R',command,str(sample)],capture_output=True,check=True)
        with sample.with_suffix('.debug.log').open('ab') as log:log.write(result.stdout+result.stderr)
        return result.stdout
    for path,parent in [('/new-directory',2),('/lost+found/nested-directory',11)]:
        debug('mkdir '+path)
        stat=debug('stat '+path)
        number=int(re.search(rb'Inode: (\d+)',stat)[1])
        with sample.open('rb') as disk:
            disk.seek(table*4096+(number-1)*256);raw=disk.read(256)
            assert struct.unpack_from('<H',raw,46)[0]==0
            block=struct.unpack_from('<I',raw,60)[0]|struct.unpack_from('<H',raw,58)[0]<<32
            disk.seek(block*4096);expected=disk.read(4096)
        newseed=crc(0xffffffff,sb[104:120],16)
        newseed=crc(newseed,struct.pack('<I',number),4);newseed=crc(newseed,raw[100:104],4)
        buf=C.create_string_buffer(b'\xa5'*4096,4096)
        assert fresh(buf,4096,newseed,count,number,parent)==0;cases+=1
        assert buf.raw==expected,'new directory differs from e2fsprogs'
        empty=C.CDLL(str(lib)).aluminos_ext4_directory_is_empty
        empty.argtypes=[C.c_void_p,C.c_size_t,C.c_uint32,C.c_uint32,C.c_uint32,C.c_uint32,C.c_uint32,C.c_int]
        def check_empty(data,result=0,first=1,up=parent):
            nonlocal cases
            assert empty(bytes(data),len(data),newseed,count,0,number,up,first)==result
            cases+=1
        check_empty(expected)
        check_empty(expected,-22,first=0)
        check_empty(expected,-22,up=parent+1)
        check_empty(expected[:4095],-22)
        for i in range(4096):
            bad=bytearray(expected);bad[i]^=1;check_empty(bad,-22)
        # Recompute checksums so malformed dot entries cannot hide behind CRC rejection.
        for offset,fmt,value in [(0,'I',number+1),(7,'B',1),(8,'B',ord('x')),(12,'I',parent+1),(19,'B',1),(20,'B',ord('x'))]:
            bad=bytearray(expected);struct.pack_into('<'+fmt,bad,offset,value)
            struct.pack_into('<I',bad,4092,crc(newseed,bytes(bad[:4084]),4084));check_empty(bad,-22)
        populated=C.create_string_buffer(expected,4096)
        assert change(populated,4096,newseed,count,0,b'child',5,12,0o100644,1)==0
        check_empty(populated.raw,-39)
        for name,wanted in [(b'.',number),(b'..',parent)]:
            out=C.c_uint32()
            assert fn(buf,4096,newseed,count,0,name,len(name),C.byref(out))==0 and out.value==wanted
            cases+=1
        with sample.open('r+b') as disk:disk.seek(block*4096);disk.write(buf.raw)
        for length,total,ino,up in [(0,count,number,parent),(4095,count,number,parent),(4097,count,number,parent),(4096,0,number,parent),(4096,count,0,parent),(4096,count,count+1,parent),(4096,count,number,0),(4096,count,number,count+1)]:
            buf=C.create_string_buffer(b'\xa5'*4096,4096)
            assert fresh(buf,length,newseed,total,ino,up)==-22 and buf.raw==b'\xa5'*4096
            cases+=1
    # Batched listing must validate the complete leaf before any callback.
    emit_type=C.CFUNCTYPE(C.c_int,C.c_void_p,C.c_uint32,C.c_uint32,C.c_void_p,C.c_uint32)
    listing=C.CDLL(str(lib)).aluminos_ext4_directory_entries
    listing.argtypes=[C.c_void_p,C.c_size_t,C.c_uint32,C.c_uint32,C.c_uint32,C.c_uint32,emit_type,C.c_void_p,C.POINTER(C.c_uint32)]
    page=original
    names=[b'.',b'..',b'lost+found',b'extent-probe',b'root-full',b'leaf-full',b'index-full']
    for i in range(40):
        name=b'entry-'+str(i).encode();page=mutate(page,name);names.append(name)
    page=mutate(page,b'nonutf8-\xff');names.append(b'nonutf8-\xff')
    def batch(data,start,expected=0):
        nonlocal cases
        entries=[]
        @emit_type
        def emit(owner,ino,kind,name,length):
            entries.append((ino,kind,C.string_at(name,length)));return 0
        next=C.c_uint32(0xfeed)
        rc=listing(bytes(data),len(data),seed,count,0,start,emit,1,C.byref(next));cases+=1
        assert rc==expected,(rc,expected)
        if rc:assert not entries and next.value==0xfeed
        else:assert len(entries)<=32 and start<next.value<=4096
        return entries,next.value
    cursor=0;found=[]
    while cursor<4096:
        entries,cursor=batch(page,cursor);found.extend(name for _,_,name in entries)
    assert found==names
    for start in [1,8,4084,4096,0xffffffff]:batch(page,start,-22)
    for i in range(4096):
        bad=bytearray(page);bad[i]^=1;batch(bad,0,-22)
    bad=bytearray(page);struct.pack_into('<H',bad,16,4);batch(checksum(bad),0,-22)
    result=subprocess.run(['e2fsck','-fn',str(sample)],capture_output=True)
    sample.with_suffix('.fsck.log').write_bytes(result.stdout+result.stderr)
    assert result.returncode==0,result.stdout+result.stderr
    return cases

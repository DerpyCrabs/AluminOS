# SPDX-License-Identifier: GPL-2.0-only
"""Linux orphan-chain staging and independent e2fsprogs recovery checks."""
import ctypes as C
import re
import shutil
import struct
import subprocess


def check(lib,image,crc):
    native=C.CDLL(str(lib));add=native.aluminos_ext4_orphan_add
    add.argtypes=[C.c_void_p,C.c_size_t,C.c_uint64,C.c_uint32,C.c_void_p,C.c_size_t,C.c_uint64,C.c_uint32]
    remove=native.aluminos_ext4_orphan_remove
    remove.argtypes=[C.c_void_p,C.c_size_t,C.c_uint64,C.c_uint32,C.c_void_p,C.c_size_t,C.c_uint32,C.c_void_p,C.c_size_t]
    next_inode=native.aluminos_ext4_orphan_next
    next_inode.argtypes=[C.c_void_p,C.c_size_t,C.c_uint64,C.c_uint32,C.c_void_p,C.c_size_t,C.POINTER(C.c_uint32)]
    ordinary=native.aluminos_ext4_probe
    ordinary.argtypes=[C.c_void_p,C.c_size_t,C.c_uint64,C.POINTER(C.c_uint64)]
    rawcheck=native.aluminos_ext4_inode
    rawcheck.argtypes=[C.c_void_p,C.c_size_t,C.c_uint64,C.c_uint32,C.c_void_p,C.c_size_t]
    def debug(path,command,write=False):
        run=subprocess.run(['debugfs',*(['-w'] if write else []),'-R',command,str(path)],capture_output=True,check=True)
        return run.stdout
    with image.open('rb') as disk:disk.seek(1024);original=disk.read(1024)
    capacity=image.stat().st_size;records={}
    for name in ('/extent-probe','/lost+found/nested','/root-full'):
        number=int(re.search(rb'Inode: (\d+)',debug(image,'stat '+name))[1])
        block,offset=re.search(rb'located at block (\d+), offset 0x([0-9a-f]+)',debug(image,'imap '+name)).groups()
        address=int(block)*4096+int(offset,16)
        with image.open('rb') as disk:disk.seek(address);raw=disk.read(256)
        records[number]=(name,address,raw)
    numbers=list(records);cases=0
    s=C.create_string_buffer(original,1024);inodes={n:C.create_string_buffer(r[2],256) for n,r in records.items()}
    head=0
    for n in numbers:
        before=inodes[n].raw;before_super=s.raw
        assert add(s,1024,capacity,n,inodes[n],256,123456789,123)==0;cases+=1
        expected_super=bytearray(before_super)
        struct.pack_into('<I',expected_super,232,n)
        struct.pack_into('<I',expected_super,96,struct.unpack_from('<I',expected_super,96)[0]|4)
        struct.pack_into('<I',expected_super,1020,crc(0xffffffff,bytes(expected_super[:1020]),1020))
        assert s.raw==bytes(expected_super)
        expected_inode=bytearray(before)
        struct.pack_into('<I',expected_inode,12,123456789);struct.pack_into('<I',expected_inode,132,123<<2)
        struct.pack_into('<I',expected_inode,20,head);struct.pack_into('<H',expected_inode,26,0)
        struct.pack_into('<H',expected_inode,124,0);struct.pack_into('<H',expected_inode,130,0)
        seed=crc(crc(crc(0xffffffff,original[104:120],16),struct.pack('<I',n),4),before[100:104],4)
        checksum=crc(seed,bytes(expected_inode),256)
        struct.pack_into('<H',expected_inode,124,checksum&65535);struct.pack_into('<H',expected_inode,130,checksum>>16)
        assert inodes[n].raw==bytes(expected_inode), 'unlink changed unrelated inode fields'
        assert struct.unpack_from('<I',s.raw,232)[0]==n
        assert struct.unpack_from('<I',inodes[n].raw,20)[0]==head
        assert struct.unpack_from('<H',inodes[n].raw,26)[0]==0
        assert inodes[n].raw[40:100]==before[40:100] # data extents remain owned
        assert inodes[n].raw[4:8]==before[4:8] and inodes[n].raw[28:32]==before[28:32]
        assert rawcheck(original,1024,capacity,n,inodes[n],256)==0
        assert crc(0xffffffff,s.raw[:1020],1020)==struct.unpack_from('<I',s.raw,1020)[0]
        assert ordinary(s,1024,capacity,C.byref(C.c_uint64()))!=0
        out=C.c_uint32(0xdeadbeef);assert next_inode(s,1024,capacity,n,inodes[n],256,C.byref(out))==0 and out.value==head
        head=n
    chain_super=s.raw;chain_inodes={n:raw.raw for n,raw in inodes.items()}
    def rejected_add(sb,raw,number=numbers[0]):
        nonlocal cases
        a=C.create_string_buffer(sb,1024);b=C.create_string_buffer(raw,256)
        assert add(a,1024,capacity,number,b,256,123456789,0)!=0
        assert a.raw==sb and b.raw==raw;cases+=1
    # Duplicate addition and every corrupt byte preserve caller storage.
    rejected_add(chain_super,chain_inodes[numbers[0]])
    for i in range(1024):
        bad=bytearray(original);bad[i]^=1;rejected_add(bytes(bad),records[numbers[0]][2])
    for i in range(256):
        bad=bytearray(records[numbers[0]][2]);bad[i]^=1;rejected_add(original,bytes(bad))
    for head in (1,8,numbers[0],0xffffffff):
        bad=bytearray(original);struct.pack_into('<I',bad,232,head);struct.pack_into('<I',bad,96,struct.unpack_from('<I',bad,96)[0]|4)
        struct.pack_into('<I',bad,1020,crc(0xffffffff,bytes(bad[:1020]),1020))
        rejected_add(bytes(bad),records[numbers[0]][2])
    def remove_one(number,previous=0,accepted=True):
        nonlocal cases
        before=(s.raw,{n:raw.raw for n,raw in inodes.items()})
        rc=remove(s,1024,capacity,number,inodes[number],256,previous,inodes[previous] if previous else None,256 if previous else 0);cases+=1
        assert (rc==0)==accepted
        if not accepted:assert (s.raw,{n:raw.raw for n,raw in inodes.items()})==before
        else:
            assert crc(0xffffffff,s.raw[:1020],1020)==struct.unpack_from('<I',s.raw,1020)[0]
            for n,raw in inodes.items():assert rawcheck(original,1024,capacity,n,raw,256)==0
            assert struct.unpack_from('<I',inodes[number].raw,20)[0]==0
    low,middle,high=numbers
    # Reclaim a middle orphan privately; preserving NEXT_ORPHAN during shrink
    # and atomically rewiring its predecessor on retirement are independent of
    # the single-head e2fsprogs scenario in check_shrink.
    callback=C.CFUNCTYPE(C.c_int,C.c_void_p,C.c_uint64,C.c_uint32)
    valid=callback(lambda owner,block,count:int(block>=2 and block+count<=capacity//4096))
    shrink=native.aluminos_ext4_orphan_shrink
    shrink.argtypes=[C.c_void_p,C.c_size_t,C.c_uint64,C.c_uint32,C.c_void_p,C.c_size_t,C.c_void_p,C.c_uint64,C.c_uint32,C.c_uint64,C.c_uint32,callback,C.c_void_p]
    retire=native.aluminos_ext4_orphan_retire
    retire.argtypes=[C.c_void_p,C.c_size_t,C.c_uint64,C.c_uint32,C.c_void_p,C.c_size_t,C.c_uint32,C.c_void_p,C.c_size_t,C.c_uint64,C.c_uint32]
    empty=struct.pack('<HHHHI',0xf30a,0,4,0,0)+bytes(48)
    a=C.create_string_buffer(chain_super,1024);b=C.create_string_buffer(chain_inodes[middle],256);c=C.create_string_buffer(chain_inodes[high],256)
    before=(a.raw,b.raw,c.raw)
    assert retire(a,1024,capacity,middle,b,256,high,c,256,123456789,123)!=0
    assert (a.raw,b.raw,c.raw)==before;cases+=1
    released=(struct.unpack_from('<I',b.raw,28)[0]|(struct.unpack_from('<H',b.raw,116)[0]<<32))//8
    assert shrink(a,1024,capacity,middle,b,256,empty,0,released,123456789,123,valid,None)==0
    assert struct.unpack_from('<I',b.raw,20)[0]==low and struct.unpack_from('<H',b.raw,26)[0]==0
    assert a.raw==chain_super and c.raw==chain_inodes[high];cases+=1
    before=(a.raw,b.raw,c.raw)
    assert retire(a,1024,capacity,middle,b,256,0,None,0,123456789,123)!=0
    assert (a.raw,b.raw,c.raw)==before;cases+=1
    assert retire(a,1024,capacity,middle,b,256,high,c,256,123456789,123)==0
    assert struct.unpack_from('<I',a.raw,232)[0]==high
    assert struct.unpack_from('<I',c.raw,20)[0]==low
    assert struct.unpack_from('<I',b.raw,20)[0]==123456789
    assert rawcheck(original,1024,capacity,middle,b,256)==0 and rawcheck(original,1024,capacity,high,c,256)==0;cases+=1
    for which in ('target','previous'):
        for offset in range(256):
            a=C.create_string_buffer(chain_super,1024)
            target=bytearray(chain_inodes[middle]);previous=bytearray(chain_inodes[high])
            (target if which=='target' else previous)[offset]^=1
            b=C.create_string_buffer(bytes(target),256);c=C.create_string_buffer(bytes(previous),256)
            assert remove(a,1024,capacity,middle,b,256,high,c,256)!=0
            assert (a.raw,b.raw,c.raw)==(chain_super,bytes(target),bytes(previous));cases+=1
            if which=='target':
                out=C.c_uint32(0xdeadbeef)
                assert next_inode(a,1024,capacity,middle,b,256,C.byref(out))!=0 and out.value==0xdeadbeef;cases+=1
    remove_one(middle,accepted=False);remove_one(high,middle,False);remove_one(low,high,False)
    remove_one(middle,high);assert struct.unpack_from('<I',inodes[high].raw,20)[0]==low
    remove_one(high);assert struct.unpack_from('<I',s.raw,232)[0]==low
    remove_one(low);assert struct.unpack_from('<I',s.raw,232)[0]==0
    assert struct.unpack_from('<I',s.raw,96)[0]&4 # never publishes clean state
    remove_one(low,accepted=False)
    # Build the actual unlinked, allocated orphan chain; Linux must recover it
    # without repairing corrupt metadata. Keep all logs and the recovered image.
    result=image.with_name('orphan-recovery.raw');shutil.copyfile(image,result)
    expected=debug(image,'cat /leaf-full')
    # A committed data transaction must replay before Linux clears the orphans.
    from replay_fixture import seed
    seed(result)
    for name,_,_ in records.values():debug(result,'unlink '+name,True)
    with result.open('r+b') as disk:
        disk.seek(1024);disk.write(chain_super)
        for n,(_,address,_) in records.items():disk.seek(address);disk.write(chain_inodes[n])
    pending=image.with_name('orphan-pending.raw');shutil.copyfile(result,pending)
    run=subprocess.run(['e2fsck','-fy',str(result)],capture_output=True)
    result.with_suffix('.recovery.log').write_bytes(run.stdout+run.stderr)
    output=run.stdout+run.stderr
    assert run.returncode in (0,1),output
    assert b'corrupt' not in output.lower() and b'Fix?' not in output and b'differences:' not in output,output
    for n in numbers:assert ('Clearing orphaned inode '+str(n)).encode() in output,output
    run=subprocess.run(['e2fsck','-fn',str(result)],capture_output=True)
    result.with_suffix('.fsck.log').write_bytes(run.stdout+run.stderr);assert run.returncode==0,run.stdout+run.stderr
    assert debug(result,'cat /leaf-full')==expected
    with result.open('rb') as disk:disk.seek(1024);recovered=disk.read(1024)
    assert struct.unpack_from('<I',recovered,232)[0]==0
    assert struct.unpack_from('<I',recovered,16)[0]==struct.unpack_from('<I',original,16)[0]+len(numbers)
    return cases+1,pending

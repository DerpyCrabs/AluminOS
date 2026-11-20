# SPDX-License-Identifier: GPL-2.0-only
import ctypes as C
import struct

def check(lib,image,crc):
    with image.open('rb') as disk:
        capacity=image.stat().st_size
        disk.seek(1024);superblock=disk.read(1024)
        number=struct.unpack_from('<I',superblock,224)[0]
        per_group=struct.unpack_from('<I',superblock,40)[0]
        disk.seek(4096+(number-1)//per_group*64);descriptor=disk.read(64)
        table=struct.unpack_from('<I',descriptor,8)[0]|(struct.unpack_from('<I',descriptor,40)[0]<<32)
        disk.seek(table*4096+((number-1)%per_group)*256);inode=disk.read(256)
        assert struct.unpack_from('<H',inode,46)[0]==0,'host fixture journal must have inline extents'
        physical=struct.unpack_from('<I',inode,60)[0]|(struct.unpack_from('<H',inode,58)[0]<<32)
        blocks=(struct.unpack_from('<I',inode,4)[0]|(struct.unpack_from('<I',inode,108)[0]<<32))//4096
        disk.seek(physical*4096);original=disk.read(4096)
    fn=C.CDLL(str(lib)).aluminos_ext4_journal
    fn.argtypes=[C.c_void_p,C.c_size_t,C.c_uint64,C.c_void_p,C.c_size_t,C.c_uint32]
    cases=0
    def test(data,accepted=False,expected=None):
        nonlocal cases
        result=fn(superblock,1024,capacity,bytes(data),len(data),blocks)
        assert (result==0)==accepted,result
        if expected is not None: assert result==expected,result
        cases+=1
    test(original,True)
    for offset,value in [(0,0),(4,99),(12,512),(16,blocks+1),(20,0),(20,blocks),(64,2),(40,0x80000000),(40,0x18)]:
        data=bytearray(original);struct.pack_into('>I',data,offset,value);test(data)
    for offset in (28,32):
        data=bytearray(original);struct.pack_into('>I',data,offset,1);test(data,expected=-117)
    data=bytearray(original);data[48]^=1;test(data,True)
    # JBD2 v3 CRC32C covers the complete 1024-byte header with its checksum zero.
    checksummed=bytearray(original);struct.pack_into('>I',checksummed,40,16)
    checksummed[80]=4;struct.pack_into('>I',checksummed,252,0)
    struct.pack_into('>I',checksummed,252,crc(0xffffffff,bytes(checksummed[:1024]),1024))
    test(checksummed,True)
    for offset in range(1024):
        data=bytearray(checksummed);data[offset]^=1;test(data)
    test(original[:4095])
    recovery=C.CDLL(str(lib)).aluminos_ext4_journal_recovery
    recovery.argtypes=[C.c_void_p,C.c_size_t,C.c_uint64,C.c_void_p,C.c_size_t,C.c_uint32,C.POINTER(C.c_uint64)]
    dirty=bytearray(superblock)
    struct.pack_into('<I',dirty,96,struct.unpack_from('<I',dirty,96)[0]|4)
    def super_csum(b):
        struct.pack_into('<I',b,1020,crc(0xffffffff,bytes(b[:1020]),1020));return b
    def journal_csum(b):
        struct.pack_into('>I',b,252,0);struct.pack_into('>I',b,252,crc(0xffffffff,bytes(b[:1024]),1024));return b
    super_csum(dirty)
    def admit(s,j,expected=0):
        nonlocal cases
        output=(C.c_uint64*7)(*([777]*7))
        result=recovery(bytes(s),len(s),capacity,bytes(j),len(j),blocks,output)
        assert result==expected,(result,expected)
        if expected:assert list(output)==[777]*7
        else:
            assert output[0]==capacity//4096 and output[1]==blocks
            assert output[3]==struct.unpack_from('>I',j,28)[0]
        cases+=1
    admit(dirty,checksummed)
    # tune2fs -U changes the filesystem UUID, not the internal JBD2 UUID.
    renamed=bytearray(dirty);renamed[104]^=1;super_csum(renamed)
    output=(C.c_uint64*7)()
    assert recovery(bytes(renamed),1024,capacity,bytes(checksummed),4096,blocks,output)==0
    assert output[6]==crc(0xffffffff,bytes(checksummed[48:64]),16)
    active=bytearray(checksummed);struct.pack_into('>I',active,28,1);journal_csum(active)
    admit(dirty,active)
    admit(superblock,active,-22)
    admit(dirty,original,-95)
    unclean=bytearray(dirty);struct.pack_into('<H',unclean,58,0);super_csum(unclean);admit(unclean,active)
    for offset,fmt,value in [(58,'H',2),(96,'I',0x800002c6)]:
        bad=bytearray(dirty);struct.pack_into('<'+fmt,bad,offset,value);super_csum(bad);admit(bad,active,-95)
    orphan=bytearray(dirty);struct.pack_into('<I',orphan,232,12);super_csum(orphan);admit(orphan,active)
    for head in (1,8,0xffffffff):
        bad=bytearray(orphan);struct.pack_into('<I',bad,232,head);super_csum(bad);admit(bad,active,-22)
    # Inspection may hide dirty fields only in a private view. The actual
    # finalization codec must reject this same superblock without changing out.
    native=C.CDLL(str(lib))
    for name,expected in [('aluminos_ext4_recovery_inspection',0),('aluminos_ext4_recovery_metadata',-95)]:
        helper=getattr(native,name);helper.argtypes=[C.c_void_p,C.c_size_t,C.c_uint64,C.c_void_p]
        output=C.create_string_buffer(b'Z'*1024,1024)
        assert helper(bytes(orphan),1024,capacity,output)==expected
        if expected:assert output.raw==b'Z'*1024
        else:
            assert struct.unpack_from('<I',output.raw,232)[0]==0
            assert not struct.unpack_from('<I',output.raw,96)[0]&4
        cases+=1
    for offset,value,error in [(28,blocks,-22),(28,0xffffffff,-22),(32,1,-117)]:
        bad=bytearray(active);struct.pack_into('>I',bad,offset,value);journal_csum(bad);admit(dirty,bad,error)
    bad=bytearray(dirty);bad[4]^=1;admit(bad,active,-22)
    return cases

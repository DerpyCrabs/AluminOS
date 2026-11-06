# SPDX-License-Identifier: GPL-2.0-only
"""Independent byte oracle for the VM's two empty orphan lifecycles.

Uses e2fsprogs CRC32C and the fixture's known layout, never native-port codecs.
Every modified home/journal page is predicted before the guest runs.
"""
import struct


def expected(image, patches, mapping, tx, crc):
    pages = {}
    with image.open('rb') as disk:
        def page(block):
            if block not in pages:
                disk.seek(block * 4096)
                pages[block] = bytearray(disk.read(4096))
            return pages[block]
        for offset, data in patches:
            assert offset % 4096 == 0 and len(data) == 4096
            pages[offset // 4096] = bytearray(data)
        u16 = lambda data, offset: struct.unpack_from('<H', data, offset)[0]
        u32 = lambda data, offset: struct.unpack_from('<I', data, offset)[0]
        put16 = lambda data, offset, value: struct.pack_into('<H', data, offset, value)
        put32 = lambda data, offset, value: struct.pack_into('<I', data, offset, value)
        sb = bytearray(page(0)[1024:2048])
        seed = crc(0xffffffff, bytes(sb[104:120]), 16)
        gd = page(1)
        table = u32(gd, 8) | (u32(gd, 40) << 32)
        bitmap_block = u32(gd, 4) | (u32(gd, 36) << 32)
        bitmap = page(bitmap_block)
        assert u32(sb, 40) >= 15

        def raw(number):
            return bytearray(page(table)[(number-1)*256:number*256])

        def inode_seed(number, data):
            return crc(crc(seed, struct.pack('<I', number), 4), bytes(data[100:104]), 4)

        def inode(number, data):
            data[124:126] = bytes(2)
            data[130:132] = bytes(2)
            checksum = crc(inode_seed(number, data), bytes(data), 256)
            put16(data, 124, checksum & 65535)
            put16(data, 130, checksum >> 16)
            page(table)[(number-1)*256:number*256] = data

        def touch(number, mtime):
            data = raw(number)
            put32(data, 12, 123456789)
            put32(data, 132, 0)
            if mtime:
                put32(data, 16, 123456789)
                put32(data, 136, 0)
            inode(number, data)

        root = raw(2)
        assert u16(root, 46) == 0 and u16(root, 42) == 1
        directory_block = u32(root, 60) | (u16(root, 58) << 32)
        directory = page(directory_block)

        def superblock():
            put32(sb, 1020, crc(0xffffffff, bytes(sb[:1020]), 1020))
            page(0)[1024:2048] = sb

        def transaction(sequence, blocks):
            records = tx(sequence, [(b, bytes(page(b))) for b in blocks], 123456789, 0)
            for i, data in enumerate(records, 1):
                pages[mapping[i]] = bytearray(data)
            header = page(mapping[0])
            struct.pack_into('>II', header, 24, sequence+2, 0)
            struct.pack_into('>I', header, 88, len(blocks)+3)
            struct.pack_into('>I', header, 252, 0)
            struct.pack_into('>I', header, 252, crc(0xffffffff, bytes(header[:1024]), 1024))

        for number, name, sequence in [(14, b'orphan-a', 16), (15, b'orphan-b', 19)]:
            offset = 0
            previous = None
            while offset < 4084:
                length = u16(directory, offset+4)
                assert length >= 8 and offset+length <= 4084
                if directory[offset+8:offset+8+directory[offset+6]] == name:
                    assert u32(directory, offset) == number and previous is not None
                    put16(directory, previous+4, u16(directory, previous+4)+length)
                    directory[offset:offset+length] = bytes(length)
                    break
                previous, offset = offset, offset+length
            else:
                raise AssertionError('missing fixture name')
            put32(directory, 4092, crc(inode_seed(2, root), bytes(directory[:4084]), 4084))
            touch(2, True)
            touch(number, False)
            data = raw(number)
            assert u32(data, 4) == 0 and u32(data, 28) == 0 and u16(data, 26) == 1
            put16(data, 26, 0)
            put32(data, 20, u32(sb, 232))
            inode(number, data)
            put32(sb, 232, number)
            put32(sb, 96, u32(sb, 96) | 4)
            superblock()
            transaction(sequence, [directory_block, table, 0])

        for number, predecessor, sequence in [(14, 15, 22), (15, 0, 25)]:
            touch(number, True)
            data = raw(number)
            if predecessor:
                prev = raw(predecessor)
                assert u32(prev, 20) == number
                put32(prev, 20, u32(data, 20))
                inode(predecessor, prev)
            else:
                assert u32(sb, 232) == number
                put32(sb, 232, u32(data, 20))
            put32(data, 20, 123456789)
            inode(number, data)
            bit = number-1
            assert bitmap[bit//8] & (1 << (bit%8))
            bitmap[bit//8] &= ~(1 << (bit%8))
            count = u16(gd, 14) | (u16(gd, 46) << 16)
            put16(gd, 14, (count+1) & 65535)
            put16(gd, 46, (count+1) >> 16)
            checksum = crc(seed, bytes(bitmap[:u32(sb, 40)//8]), u32(sb, 40)//8)
            put16(gd, 26, checksum & 65535)
            put16(gd, 58, checksum >> 16)
            put16(gd, 30, 0)
            put16(gd, 30, crc(crc(seed, bytes(4), 4), bytes(gd[:64]), 64) & 65535)
            put32(sb, 16, u32(sb, 16)+1)
            superblock()
            transaction(sequence, [0, table, 1, bitmap_block])
        put32(sb, 96, u32(sb, 96) & ~4)
        put16(sb, 58, 1)
        superblock()
    return [(block*4096, list(data)) for block, data in pages.items()]

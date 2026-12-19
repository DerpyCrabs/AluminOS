import os
import errno
import fcntl
from pathlib import Path
import struct
import subprocess
import tempfile
import unittest
from unittest.mock import patch
import zlib
from image import (check_tools, boot_files, create, tables, extract_root, SECTOR, ESP_TYPE, DATA_TYPE,
                   configure_raw_image, filesystem_magic, file_flags, BTRFS_SUPER_MAGIC,
                   FS_COMPR_FL, FS_NOCOMP_FL, FS_NOCOW_FL, copy_extent)


def mapped_extent_flags(fd):
    """Read FIEMAP after sync; retained images themselves are never modified."""
    start = 0
    length = os.fstat(fd).st_size
    flags = []
    while start < length:
        mapping = bytearray(32 + 64 * 56)
        struct.pack_into('=QQIIII', mapping, 0, start, length-start, 1, 0, 64, 0)
        fcntl.ioctl(fd, 0xc020660b, mapping, True)  # FS_IOC_FIEMAP, FIEMAP_FLAG_SYNC
        count = struct.unpack_from('=I', mapping, 20)[0]
        if not count:
            break
        for index in range(count):
            logical, _, size, _, _, attributes, _, _, _ = struct.unpack_from('=QQQQQIIII', mapping, 32+index*56)
            flags.append(attributes)
        following = logical + size
        if following <= start:
            raise AssertionError('FIEMAP did not advance')
        start = following
        if attributes & 1:  # FIEMAP_EXTENT_LAST
            break
    return flags


class ImageTests(unittest.TestCase):
    def test_range_copy_preserves_surroundings_and_source(self):
        for fallback in (False,True):
            with tempfile.TemporaryDirectory() as temporary:
                root=Path(temporary);source=root/'source';dest=root/'destination'
                source.write_bytes(b'A'*4096+b'B'*4096+b'C'*4096)
                dest.write_bytes(b'X'*16384)
                with source.open('rb') as before,dest.open('r+b') as after:
                    before.seek(4096);after.seek(8192)
                    if fallback:
                        with patch('image.fcntl.ioctl',side_effect=OSError(errno.EOPNOTSUPP,'unsupported')):
                            copy_extent(before,after,4096)
                    else:copy_extent(before,after,4096)
                    self.assertEqual(before.tell(),8192);self.assertEqual(after.tell(),12288)
                    after.seek(8192);after.write(b'Z')
                self.assertEqual(source.read_bytes(),b'A'*4096+b'B'*4096+b'C'*4096)
                self.assertEqual(dest.read_bytes(),b'X'*8192+b'Z'+b'B'*4095+b'X'*4096)

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory(dir=Path(__file__).resolve().parents[2]/'target')
        self.addCleanup(self.tmp.cleanup)
        self.work = Path(self.tmp.name)
        self.fat = self.work/'fat'
        (self.fat/'EFI/BOOT').mkdir(parents=True)
        (self.fat/'EFI/BOOT/BOOTX64.EFI').write_bytes(b'EFI test fixture')
        (self.fat/'kernel').write_bytes(b'kernel test fixture')
        (self.fat/'launch-contract').write_bytes(b'contract')
        (self.fat/'limine.conf').write_text('timeout: 0\n/AluminOS\n protocol: limine\n path: boot():/kernel\n module_path: boot():/launch-contract\n')
        self.root = self.work/'root.raw'
        data = bytearray(4096);data[1080:1082]=b'\x53\xef'
        self.root.write_bytes(data)
        self.output = self.work/'disk.raw'

    def test_missing_tools_fail_before_image_creation(self):
        with patch('image.shutil.which',return_value=None):
            with self.assertRaisesRegex(ValueError,'missing GPT image tools'):
                create(self.fat,self.root,self.output)
        self.assertFalse(self.output.exists())

    def test_other_filesystems_preserve_storage_defaults_without_inode_ioctls(self):
        with self.output.open('xb') as stream:
            with patch('image.filesystem_magic', return_value=0xef53), patch('image.file_flags') as flags:
                policy = configure_raw_image(stream.fileno())
            flags.assert_not_called()
            self.assertEqual(policy['compression'], 'unchanged-non-btrfs')
            self.assertEqual(stream.tell(), 0)

    def test_btrfs_policy_failure_aborts_image_before_any_bytes_are_written(self):
        with patch('image.filesystem_magic', return_value=BTRFS_SUPER_MAGIC), \
             patch('image.file_flags', side_effect=PermissionError('inode flags denied')):
            with self.assertRaisesRegex(RuntimeError, 'Btrfs compression'):
                create(self.fat, self.root, self.output)
        self.assertTrue(self.output.exists())
        self.assertEqual(self.output.stat().st_size, 0)
        self.assertEqual(self.output.stat().st_blocks, 0)

    def test_storage_policy_refuses_existing_nonempty_raw_images(self):
        self.output.write_bytes(b'existing retained evidence')
        with self.output.open('r+b') as stream:
            with self.assertRaisesRegex(ValueError, 'empty regular file'):
                configure_raw_image(stream.fileno())
        self.assertEqual(self.output.read_bytes(), b'existing retained evidence')

    def test_btrfs_image_has_no_compressed_extents_and_retains_cow_and_checksums(self):
        directory = os.open(self.work, os.O_RDONLY | os.O_DIRECTORY)
        try:
            if filesystem_magic(directory) != BTRFS_SUPER_MAGIC:
                self.skipTest('real compression regression requires Btrfs')
            inherited = file_flags(directory)
            if inherited & FS_NOCOW_FL:
                self.skipTest('test directory disables CoW; cannot qualify compressed CoW storage')
            file_flags(directory, (inherited & ~FS_NOCOMP_FL) | FS_COMPR_FL)
        finally:
            os.close(directory)
        # Establish that this actual host compresses newly inherited files.
        # Otherwise absence of encoded extents would not exercise the defect.
        with (self.work/'compressed-control.raw').open('xb') as stream:
            self.assertTrue(file_flags(stream.fileno()) & FS_COMPR_FL)
            stream.write(b'compressible raw-image fixture\n' * 65536)
            stream.flush();os.fsync(stream.fileno())
            control = mapped_extent_flags(stream.fileno())
        self.assertTrue(any(flags & 8 for flags in control), 'control must contain FIEMAP_EXTENT_ENCODED')
        layout = create(self.fat, self.root, self.output)
        self.assertEqual(layout['host_image_policy']['compression'], 'disabled')
        with self.output.open('rb') as stream:
            flags = file_flags(stream.fileno())
            self.assertTrue(flags & FS_NOCOMP_FL)
            self.assertFalse(flags & (FS_COMPR_FL | FS_NOCOW_FL))
            extents = mapped_extent_flags(stream.fileno())
            self.assertTrue(extents)
            self.assertFalse(any(flags & 8 for flags in extents), 'raw image must not contain encoded extents')
            stream.seek(layout['root']['start'] * SECTOR)
            self.assertEqual(stream.read(self.root.stat().st_size), self.root.read_bytes())
        extracted = self.work/'extracted-uncompressed.raw'
        extract_root(self.output, layout, extracted)
        self.assertEqual(extracted.read_bytes(), self.root.read_bytes())
        with extracted.open('rb') as stream:
            self.assertTrue(file_flags(stream.fileno()) & FS_NOCOMP_FL)
            self.assertFalse(any(flags & 8 for flags in mapped_extent_flags(stream.fileno())))

    def test_primary_backup_crc_and_nonoverlapping_partitions(self):
        regions, layout = tables(131072, 262144, 'fixture')
        by_lba = dict(regions)
        for position, alternate in [(1, layout['sectors']-1),(layout['sectors']-1,1)]:
            h = bytearray(by_lba[position]);saved=struct.unpack_from('<I',h,16)[0]
            struct.pack_into('<I',h,16,0)
            self.assertEqual(zlib.crc32(h[:92]),saved)
            self.assertEqual(struct.unpack_from('<QQ',h,24),(position,alternate))
            array = by_lba[struct.unpack_from('<Q',h,72)[0]]
            self.assertEqual(zlib.crc32(array),struct.unpack_from('<I',h,88)[0])
        self.assertEqual(by_lba[2],by_lba[layout['sectors']-33])
        self.assertEqual(by_lba[2][:16],ESP_TYPE.bytes_le)
        self.assertEqual(by_lba[2][128:144],DATA_TYPE.bytes_le)
        self.assertLessEqual(layout['esp']['start']+layout['esp']['sectors'],layout['root']['start'])
        self.assertLess(layout['root']['start']+layout['root']['sectors'],layout['sectors']-33)
        self.assertEqual(tables(131072,262144,'fixture'),(regions,layout))

    def test_existing_destination_and_symlinks_cannot_be_overwritten(self):
        self.output.write_bytes(b'existing OS disk')
        with self.assertRaises(FileExistsError):create(self.fat,self.root,self.output)
        self.assertEqual(self.output.read_bytes(),b'existing OS disk')
        self.output.unlink();self.output.symlink_to(self.root)
        before=self.root.read_bytes()
        with self.assertRaises(FileExistsError):create(self.fat,self.root,self.output)
        self.assertEqual(self.root.read_bytes(),before)

    def test_desktop_assets_remain_on_ext4(self):
        for path in ("licenses/Inter.LICENSE", "res/fonts/Inter.ttf"):
            asset = self.fat / path
            asset.parent.mkdir(parents=True, exist_ok=True)
            asset.write_bytes(b"desktop")
        self.assertEqual(set(boot_files(self.fat, "BOOTX64.EFI")),
                         {"kernel", "launch-contract", "limine.conf", "BOOTX64.EFI"})

    def test_external_config_missing_inputs_and_foreign_efi_are_rejected(self):
        (self.fat/'limine.conf').write_text('path: boot():/missing\n')
        with self.assertRaises(ValueError):boot_files(self.fat,'BOOTX64.EFI')
        (self.fat/'limine.conf').write_text('path: boot():/kernel\n')
        (self.fat/'EFI/Microsoft').mkdir();(self.fat/'EFI/Microsoft/bootmgfw.efi').write_bytes(b'Windows')
        with self.assertRaisesRegex(ValueError,'unexpected EFI'):boot_files(self.fat,'BOOTX64.EFI')

    def test_fat_names_are_unique_and_regular(self):
        (self.fat/'KERNEL').write_bytes(b'other')
        with self.assertRaisesRegex(ValueError,'duplicate'):boot_files(self.fat,'BOOTX64.EFI')
        (self.fat/'KERNEL').unlink();(self.fat/'link').symlink_to(self.root)
        with self.assertRaisesRegex(ValueError,'symlink'):boot_files(self.fat,'BOOTX64.EFI')

    def test_real_fat_image_contains_private_boot_files_and_exact_root(self):
        original={p.relative_to(self.fat):p.read_bytes() for p in self.fat.rglob('*') if p.is_file()}
        layout=create(self.fat,self.root,self.output)
        with self.output.open('rb') as disk:
            disk.seek(layout['root']['start']*SECTOR)
            self.assertEqual(disk.read(self.root.stat().st_size),self.root.read_bytes())
            disk.seek(layout['esp']['start']*SECTOR)
            boot=disk.read(512)
            self.assertEqual(boot[82:90],b'FAT32   ')
        esp=str(self.output)+'@@'+str(layout['esp']['start']*SECTOR)
        def read(name):return subprocess.check_output(['mtype','-i',esp,'::/'+name])
        config=read('EFI/AluminOS/limine.conf')
        self.assertIn(b'boot():/EFI/AluminOS/kernel',config)
        self.assertEqual(config,read('EFI/BOOT/limine.conf'))
        self.assertEqual(read('EFI/AluminOS/kernel'),b'kernel test fixture')
        self.assertEqual(read('EFI/BOOT/BOOTX64.EFI'),b'EFI test fixture')
        self.assertEqual(original,{p.relative_to(self.fat):p.read_bytes() for p in self.fat.rglob('*') if p.is_file()})
        self.assertEqual(os.stat(self.output).st_mode&0o777,0o600)
        selector=read('EFI/AluminOS/root-volume')
        self.assertEqual(len(selector),24);self.assertEqual(selector[:8],b'ALUMROOT')
        self.assertIn(b'module_string: aluminos-root-volume-v1',config)
        extracted=self.work/'extracted.raw'
        extract_root(self.output,layout,extracted)
        self.assertEqual(extracted.read_bytes(),self.root.read_bytes())
        with self.output.open('r+b') as disk:
            disk.seek(layout['esp']['start']*SECTOR+4096);disk.write(b'changed')
        with self.assertRaisesRegex(ValueError,'outside root'):
            extract_root(self.output,layout,self.work/'rejected.raw')
        self.assertFalse((self.work/'rejected.raw').exists())

if __name__=='__main__':unittest.main()

import os
from pathlib import Path
import struct
import subprocess
import tempfile
import unittest
from unittest.mock import patch
import zlib
from image import check_tools, boot_files, create, tables, extract_root, SECTOR, ESP_TYPE, DATA_TYPE


class ImageTests(unittest.TestCase):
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

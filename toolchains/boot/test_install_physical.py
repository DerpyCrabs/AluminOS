"""Physical deployment tests using disposable directories and offline ext4."""
import contextlib
import gzip
import io
import json
from pathlib import Path
import shutil
import struct
import tarfile
import tempfile
import unittest
from unittest.mock import patch

if __package__:
    from . import install_physical as installer
else:
    import install_physical as installer


class PhysicalInstall(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        self.esp = self.root/'EFI/AluminOS'
        self.esp.mkdir(parents=True)
        self.mounts = self.root/'mounts'
        self.mounts.write_text(f'/dev/fake {self.root} vfat rw 0 0\n')
        patcher = patch.object(installer, 'MOUNTS', self.mounts)
        patcher.start()
        self.addCleanup(patcher.stop)
        self.fat = self.root/'deployment/fat'
        self.fat.mkdir(parents=True)
        for name in ['kernel', *installer.MODULES]:
            (self.fat/name).write_bytes(name.encode())
        self.resource = 'res/ladybird/desktop/group.html'
        with tarfile.open(self.fat/'browser-resources.tar', 'w') as archive:
            for name in [self.resource, 'licenses/LICENSE']:
                item = tarfile.TarInfo(name)
                item.size = len(name)
                archive.addfile(item, io.BytesIO(name.encode()))

    def invoke(self, *args, ok=True):
        output = io.StringIO()
        with contextlib.redirect_stdout(output):
            status = installer.main([str(self.fat.parent), '--esp', str(self.esp), *map(str, args)])
        result = json.loads(output.getvalue())
        self.assertEqual(status == 0, ok, result)
        self.assertEqual(result['verified'], ok)
        return result

    @unittest.skipUnless(all(shutil.which(x) for x in ('mke2fs', 'debugfs', 'e2fsck')), 'requires ext4 tools')
    def test_ext4_deployment_and_drift(self):
        seed = self.root/'seed'
        preserved = ['home/browser/profiles/test.txt', 'native/quake/id1/pak0.pak']
        stale = 'res/ladybird/old.html'
        for name in [*preserved, stale]:
            path = seed/name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(name.encode())
        image = self.root/'root.ext4'
        installer.volume.run(['mke2fs', '-q', '-t', 'ext4', '-b', '4096', '-d', str(seed), '-F', str(image), '16384'])
        gen = self.esp/self.invoke('--ext4', image)['generation']
        self.assertEqual(gzip.decompress((gen/'kernel.gz').read_bytes()), (self.fat/'kernel').read_bytes())
        for name in [*preserved, self.resource]:
            self.assertEqual(installer.volume.debug(image, 'cat /'+name), name.encode())
        self.assertIn(b'0444', installer.volume.debug(image, 'stat /'+self.resource))
        self.assertNotIn(b'Inode:', installer.volume.debug(image, 'stat /'+stale))
        self.assertIn(b'0700', installer.volume.debug(image, 'stat /etc/aluminos'))
        self.invoke('--ext4', image, '--verify-only')
        installer.volume.run(['debugfs', '-w', '-R', f'write {seed/stale} /{stale}', str(image)])
        self.invoke('--ext4', image, '--verify-only', ok=False)
        for name in [stale, self.resource]:
            installer.volume.run(['debugfs', '-w', '-R', 'rm /'+name, str(image)])
        self.invoke('--ext4', image, '--verify-only', ok=False)

    @unittest.skipUnless(all(shutil.which(x) for x in ('mke2fs', 'debugfs', 'e2fsck')), 'requires ext4 tools')
    def test_journal_upgrade(self):
        bundle = self.fat/'browser-resources.tar'
        files = installer.resources(bundle)
        for before, after in ((0, 17), (18, 19)):
            with self.subTest(features=before):
                image = self.root/f'{before}.ext4'
                installer.volume.run(['mke2fs', '-q', '-t', 'ext4', '-b', '4096', '-F', str(image), '4096'])
                offset, raw, _, features, _ = installer.read_journal_header(image)
                self.assertEqual(features, 0)
                if before == 18:
                    # Model a clean Linux journal with 64BIT and CSUM_V3.
                    header = bytearray(raw)
                    struct.pack_into('>I', header, 40, before)
                    header[80] = 4
                    struct.pack_into('>I', header, 252, 0)
                    crc = 0xffffffff
                    for byte in header[:1024]:
                        crc ^= byte
                        for _ in range(8):
                            crc = (crc >> 1) ^ (0x82f63b78 if crc & 1 else 0)
                    struct.pack_into('>I', header, 252, crc)
                    with image.open('r+b') as disk:
                        disk.seek(offset)
                        disk.write(header)
                original = installer.digest(image)
                with self.assertRaisesRegex(ValueError, 'REVOKE'):
                    installer.verify_ext4(image, files)
                self.assertEqual(installer.digest(image), original)
                installer.sync_ext4_resources(image, bundle)
                self.assertEqual(installer.read_journal_header(image)[2:], (0, after, 4))
                installer.verify_ext4(image, files)

    def test_rejects_local_journal_peer(self):
        with patch.object(installer, 'local_ipv4_addresses', return_value={'192.168.8.170'}):
            result = self.invoke('--no-compress-kernel', '--journal-peer', '192.168.8.170:48162', ok=False)
        self.assertIn('local address on this machine', result['error'])

    def test_rejects_non_vfat_esp_root(self):
        self.mounts.write_text('/dev/nvme0n1p7 /efi vfat rw 0 0\n/dev/nvme0n1p8 / btrfs rw 0 0\n')
        result = self.invoke('--no-compress-kernel', ok=False)
        self.assertIn('not a mounted vfat filesystem', result['error'])
        self.assertIn('/efi', result['error'])

    def test_pruning(self):
        for name in ['BOOTX64.EFI', *installer.SHARED]:
            (self.esp/name).write_bytes(name.encode())
        generations = [self.invoke('--no-compress-kernel')['generation'] for _ in range(3)]
        self.assertEqual({p.name for p in self.esp.glob('gen-*')}, set(generations[-2:]))
        self.invoke('--retain', 1)
        self.assertTrue((self.esp/generations[-1]).is_dir())
        for name in ['BOOTX64.EFI', *installer.SHARED]:
            self.assertEqual((self.esp/name).read_bytes(), name.encode())

    def test_bootnext(self):
        entries = b'\nBoot0003* Linux\nBoot0006* AluminOS\n'
        with patch.object(installer.volume, 'run', return_value=b'BootOrder: 0006,0003'+entries) as run:
            self.invoke('--bootnext', '0006', ok=False)
            run.assert_called_once_with(['efibootmgr'])
        with patch.object(installer.volume, 'run', return_value=b'BootOrder: 0003,0006'+entries) as run:
            self.invoke('--bootnext', '0006')
            run.assert_called_with(['efibootmgr', '--bootnext', '0006'])

    def test_compressed_kernel_prefix_guard(self):
        gen = self.invoke()['generation']
        config = (self.esp/'limine.conf').read_text()
        self.assertIn(f'path: $boot():/EFI/AluminOS/{gen}/kernel.gz', config)
        self.invoke('--verify-only')
        # Dropping Limine's '$' decompression prefix on a gzipped kernel must fail verification.
        (self.esp/'limine.conf').write_text(config.replace('$boot():/', 'boot():/', 1))
        self.assertIn('$boot():/', self.invoke('--verify-only', ok=False)['error'])

    def test_no_watchdog_omits_trial_watchdog_module(self):
        (self.esp/'trial-watchdog').write_bytes(b'\x00\x3c')
        res = self.invoke('--no-watchdog')
        self.assertFalse(res['watchdog'])
        config = (self.esp/'limine.conf').read_text()
        self.assertNotIn('trial-watchdog', config)
        self.assertNotIn('aluminos-trial-watchdog-v1', config)
        self.assertTrue((self.esp/'trial-watchdog').exists())
        res_default = self.invoke()
        self.assertTrue(res_default['watchdog'])
        self.assertIn('aluminos-trial-watchdog-v1', (self.esp/'limine.conf').read_text())

    def test_mounted_device(self):
        image = self.root/'root.ext4'
        image.touch()
        alias = self.root/'alias'
        alias.symlink_to(image)
        mounts = self.root/'mounts'
        mounts.write_text(f'{alias} /somewhere ext4 rw 0 0\n')
        with patch.object(installer, 'MOUNTS', mounts):
            self.assertIn('mounted', self.invoke('--ext4', image, ok=False)['error'])
        self.assertEqual(list(self.esp.iterdir()), [])


if __name__ == '__main__':
    unittest.main()

# SPDX-License-Identifier: MIT
import hashlib
import io
from pathlib import Path
import subprocess
import sqlite3
import tarfile
import tempfile
import unittest
from unittest.mock import patch
import browser_volume as volume


class BrowserVolume(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.addCleanup(self.temporary.cleanup)
        self.root = Path(self.temporary.name)
        self.bundle = self.root/'resources.tar'
        self.image = self.root/'root.raw'

    def archive(self, records):
        with tarfile.open(self.bundle, 'w', format=tarfile.USTAR_FORMAT) as archive:
            for name, data, kind in records:
                info = tarfile.TarInfo(name)
                info.type = kind
                info.size = len(data) if kind == tarfile.REGTYPE else 0
                archive.addfile(info, io.BytesIO(data))
        return hashlib.sha256(self.bundle.read_bytes()).hexdigest()

    def test_batched_metadata_matches_independent_replies_and_rejects_missing_path(self):
        digest=self.archive([('res/a',b'data',tarfile.REGTYPE)])
        volume.create(self.bundle,digest,self.image)
        names=['/','/home/browser','/res/a']
        with patch.object(volume,'run',wraps=volume.run) as calls:
            observed=volume.metadata(self.image,names)
            self.assertEqual(calls.call_count,1)
        for name in names:
            self.assertEqual(observed[name].strip(),volume.debug(self.image,'stat '+name).decode().strip())
        self.assertNotIn('Inode:',volume.metadata(self.image,['/missing'])['/missing'])
        with self.assertRaisesRegex(ValueError,'unsafe'):
            volume.metadata(self.image,['/res/a\nrm /res/a'])
        with patch.object(volume,'run',return_value=b'debugfs: stat /wrong\n'):
            with self.assertRaisesRegex(ValueError,'mismatch'):
                volume.metadata(self.image,['/res/a'])

    def test_real_ext4_resources_private_profile_and_independent_validation(self):
        digest = self.archive([('res/html/default.css', b'body{color:blue}', tarfile.REGTYPE),
                               ('res/fonts/font.bin', bytes(range(256))*25, tarfile.REGTYPE)])
        files = volume.create(self.bundle, digest, self.image)
        self.assertEqual(self.image.stat().st_size, 128*1024*1024)
        self.assertEqual(self.image.stat().st_mode & 0o777, 0o600)
        self.assertIn(b'1000', volume.debug(self.image, 'stat /home/browser'))
        # Content and DAC errors must fail independent acceptance, even when
        # e2fsck itself still considers the image structurally sound.
        subprocess.run(['debugfs', '-w', '-R', 'set_inode_field /home/browser mode 040755', str(self.image)], capture_output=True, check=True)
        with self.assertRaisesRegex(ValueError, 'identity/mode'):
            volume.verify(self.image, files)
        subprocess.run(['debugfs', '-w', '-R', 'set_inode_field /home/browser mode 040700', str(self.image)], capture_output=True, check=True)
        subprocess.run(['debugfs', '-w', '-R', 'rm /res/html/default.css', str(self.image)], capture_output=True, check=True)
        with self.assertRaisesRegex(ValueError, 'content mismatch'):
            volume.verify(self.image, files)

    def test_desktop_settings_directory_survives_repeated_preparation(self):
        digest = self.archive([('res/a', b'data', tarfile.REGTYPE)])
        volume.create(self.bundle, digest, self.image)
        volume.prepare_desktop_config_directory(self.image)
        path = '/etc/aluminos/desktop.json'
        settings = self.root/'desktop.json'
        settings.write_bytes(b'{"version":1}')
        volume.run(['debugfs', '-w', '-R', f'write {settings} {path}', str(self.image)])
        volume.prepare_desktop_config_directory(self.image)
        self.assertEqual(volume.debug(self.image, 'cat '+path), settings.read_bytes())
        self.assertRegex(volume.debug(self.image, 'stat /etc/aluminos'), rb'User:\s+1000\s+Group:\s+1000')

    def test_complete_root_keeps_both_apps_and_private_game_state(self):
        digest = self.archive([('res/a', b'browser resource', tarfile.REGTYPE)])
        installed = {'native/quake/id1/pak0.pak': b'PACKzero',
                     'native/quake/id1/pak1.pak': b'PACKone',
                     'native/quake-command': b'vkquake\0'}
        files = volume.create(self.bundle, digest, self.image, installed_files=installed)
        self.assertEqual(volume.debug(self.image, 'cat /res/a'), b'browser resource')
        self.assertEqual(volume.debug(self.image, 'cat /native/quake/id1/pak1.pak'), b'PACKone')
        volume.verify(self.image, files)
        volume.run(['debugfs', '-w', '-R', 'set_inode_field /native/quake-user uid 0', str(self.image)])
        with self.assertRaisesRegex(ValueError, 'identity/mode'):
            volume.verify(self.image, files)

    def test_installed_data_cannot_replace_system_paths(self):
        digest = self.archive([('res/a', b'x', tarfile.REGTYPE)])
        for name in ('../escape', 'res/a', 'home/browser', 'native/../escape'):
            with self.assertRaisesRegex(ValueError, 'installed application'):
                volume.create(self.bundle, digest, self.image, installed_files={name:b'x'})
            self.assertFalse(self.image.exists())

    def test_existing_file_and_symlink_are_never_formatted(self):
        digest = self.archive([('res/a', b'x', tarfile.REGTYPE)])
        self.image.write_bytes(b'valuable bytes')
        with self.assertRaises(FileExistsError): volume.create(self.bundle, digest, self.image)
        self.assertEqual(self.image.read_bytes(), b'valuable bytes')
        link = self.root/'alias.raw'
        link.symlink_to(self.image)
        with self.assertRaises(FileExistsError): volume.create(self.bundle, digest, link)
        self.assertEqual(self.image.read_bytes(), b'valuable bytes')

    def test_profile_oracle_requires_real_database_and_private_directory(self):
        digest = self.archive([('res/a', b'x', tarfile.REGTYPE)])
        volume.create(self.bundle, digest, self.image)
        with self.assertRaisesRegex(ValueError, 'profile identity'):
            volume.verify_profile(self.image)
        for path in ('/home/browser/profiles', '/home/browser/profiles/browser'):
            for command in ('mkdir '+path, 'set_inode_field '+path+' uid 1000',
                            'set_inode_field '+path+' gid 1000', 'set_inode_field '+path+' mode 040700'):
                volume.run(['debugfs', '-w', '-R', command, str(self.image)])
        with self.assertRaisesRegex(ValueError, 'SQLite storage'):
            volume.verify_profile(self.image)
        database = self.root/'profile.db'
        connection = sqlite3.connect(database)
        connection.executescript('CREATE TABLE Cookies(name,value,domain,path,secure,http_only,persistent); CREATE TABLE WebStorage(storage_endpoint,storage_key,bottle_key,bottle_value); CREATE TABLE HSTSPolicies(domain,include_sub_domains);')
        nonce='b'*32
        connection.execute('INSERT INTO WebStorage VALUES(?,?,?,?)',(2,'https://aluminos.test','aluminos.ext4.restart',nonce))
        connection.executemany('INSERT INTO Cookies VALUES(?,?,?,?,?,?,?)',[(name,nonce,'aluminos.test','/',1,hidden,1) for name,hidden in [('client_token',0),('server_token',1)]])
        connection.execute("INSERT INTO HSTSPolicies VALUES('aluminos.test',1)")
        connection.execute("INSERT INTO WebStorage VALUES(2,'https://example.test','user-key','keep')")
        connection.execute("INSERT INTO Cookies VALUES('session','keep','aluminos.test','/',1,0,1)")
        connection.execute("INSERT INTO HSTSPolicies VALUES('example.test',1)")
        connection.commit()
        connection.close()
        volume.run(['debugfs', '-w', '-R', f'write {database} /home/browser/profiles/browser/Storage.db', str(self.image)])
        volume.verify_profile(self.image,nonce)
        with self.assertRaisesRegex(ValueError,'localStorage mismatch'):volume.verify_profile(self.image,'c'*32)
        volume.verify_profile(self.image)
        volume.run(['debugfs', '-w', '-R', 'set_inode_field /home/browser/profiles/browser mode 040755', str(self.image)])
        with self.assertRaisesRegex(ValueError, 'profile identity'):
            volume.verify_profile(self.image)

    def test_rejects_untrusted_archive_before_creating_output(self):
        records = [[(name, b'x', tarfile.REGTYPE)] for name in
                   ('/res/a', '../a', 'res/../a', 'res//a', 'res/./a', 'res/a\nb',
                    'res/a b', 'home/a', 'tmp/a', 'lost+found/a')]
        records += [[('res/link', b'', kind)] for kind in (tarfile.SYMTYPE, tarfile.LNKTYPE, tarfile.CHRTYPE)]
        records += [[('res/a', b'x', tarfile.REGTYPE)]*2,
                    [('res/a', b'x', tarfile.REGTYPE), ('res/a/b', b'y', tarfile.REGTYPE)], []]
        for entries in records:
            with self.subTest(entries=entries):
                digest = self.archive(entries)
                with self.assertRaises(ValueError): volume.create(self.bundle, digest, self.image)
                self.assertFalse(self.image.exists())
        self.archive([('res/a', b'x', tarfile.REGTYPE)])
        with self.assertRaisesRegex(ValueError, 'digest'): volume.create(self.bundle, '0'*64, self.image)
        self.assertFalse(self.image.exists())



    def test_private_pak_names_magic_and_capacity_are_checked_before_install(self):
        from system_root_store import private_paks,install_paks
        assets=self.root/'id1';assets.mkdir()
        (assets/'PAK0.PAK').write_bytes(b'PACKzero')
        with self.assertRaisesRegex(ValueError,'missing or ambiguous'):private_paks(assets)
        (assets/'pak1.pak').write_bytes(b'PACKone')
        self.assertEqual(len(private_paks(assets)),2)
        duplicate=assets/'pak0.pak';duplicate.write_bytes(b'PACKduplicate')
        with self.assertRaisesRegex(ValueError,'ambiguous'):private_paks(assets)
        duplicate.unlink()
        (assets/'pak1.pak').write_bytes(b'bad magic')
        with self.assertRaisesRegex(ValueError,'invalid'):private_paks(assets)
        with (assets/'pak1.pak').open('wb') as output:output.truncate(96*1024*1024)
        with self.assertRaisesRegex(ValueError,'capacity'):private_paks(assets)
        for payloads in ({},{'native/quake/id1/pak0.pak':b'PACKzero'},
                         {'native/quake/id1/pak0.pak':b'PACKzero','native/quake/id1/pak1.pak':b'bad'}):
            with self.assertRaisesRegex(ValueError,'invalid private'):
                install_paks(self.root/'missing.raw',self.image,payloads,{},self.root)
            self.assertFalse(self.image.exists())

    def test_published_generation_survives_copy_to_another_directory(self):
        import json
        from shutil import copyfile
        from system_root_store import SystemRootStore
        store = SystemRootStore(self.root)
        name = 'system-root-' + '1' * 32 + '.raw'
        with (self.root / name).open('wb') as image:
            image.truncate(128 * 1024 * 1024)
        store.receipt.write_text(json.dumps(dict(image=name, identity=[0]*6)))
        moved = self.root / 'moved'
        moved.mkdir()
        copyfile(store.receipt, moved / store.receipt.name)
        with (moved / name).open('wb') as image:
            image.truncate((self.root / name).stat().st_size)
        self.assertEqual(SystemRootStore(moved).active()[0], moved / name)

    def test_resource_upgrade_preserves_user_data_and_refuses_unowned_conflicts(self):
        import system_root_store as store
        large_resource = ('res/ui-bundle', b'x' * (8 * 1024 * 1024 + 1), tarfile.REGTYPE)
        digest=self.archive([('res/keep',b'old',tarfile.REGTYPE),('res/remove',b'remove',tarfile.REGTYPE),large_resource])
        old=volume.create(self.bundle,digest,self.image)
        marker=self.root/'private';marker.write_bytes(b'private profile and save')
        for name in ('/home/browser/keep','/native/quake-user/keep','/res/unowned'):
            volume.run(['debugfs','-w','-R','write '+str(marker)+' '+name,str(self.image)])
        paks={'native/quake/id1/pak0.pak':b'PACKzero','native/quake/id1/pak1.pak':b'PACKone'}
        installed=self.root/'installed.raw';installation=self.root/'install';installation.mkdir()
        store.install_paks(self.image,installed,paks,old,installation)
        deployment=self.root/'deployment';deployment.mkdir()
        owner=store.SystemRootStore(deployment)
        owner.publish(installed,old|paks,digest,'1'*32)
        active,receipt=owner.active(digest)
        new_digest=self.archive([('res/keep',b'updated',tarfile.REGTYPE),('res/sub/new',b'new',tarfile.REGTYPE),large_resource])
        new=volume.resources(self.bundle,new_digest)
        previous=store.previous_resources(active,receipt,new,new_digest)
        self.assertEqual(previous,old)
        candidate=self.root/'updated.raw';evidence=self.root/'update';evidence.mkdir()
        files=store.update_resources(active,candidate,previous,new,paks,evidence)
        for name in ('/home/browser/keep','/native/quake-user/keep','/res/unowned'):
            self.assertEqual(volume.debug(candidate,'cat '+name),b'private profile and save')
        self.assertNotIn('Inode:',volume.debug(candidate,'stat /res/remove').decode())
        self.assertEqual(volume.debug(candidate,'cat /res/keep'),b'updated')
        for name,data in paks.items():self.assertEqual(volume.debug(candidate,'cat /'+name),data)
        owner.publish(candidate,files,new_digest,'2'*32)
        active,receipt=owner.active(new_digest)
        before=owner.receipt.read_bytes()
        failed=self.root/'conflict.raw'
        with self.assertRaisesRegex(ValueError,'unowned path'):
            store.update_resources(active,failed,new,{'res/unowned':b'replace'}, paks,self.root)
        self.assertFalse(failed.exists())
        self.assertEqual(owner.receipt.read_bytes(),before)
        self.assertEqual(volume.debug(active,'cat /res/unowned'),b'private profile and save')
        legacy=dict(receipt);legacy.pop('resources_files_sha256')
        self.assertEqual(store.previous_resources(active,legacy,new,new_digest),new)
        with self.assertRaisesRegex(ValueError,'authenticated previous'):
            store.previous_resources(active,legacy,{'res/new':b'x'},'f'*64)

    def test_transactional_install_runtime_request_and_failure_preserve_active_root(self):
        import json
        from unittest.mock import patch
        import system_root_store as store
        digest=self.archive([('res/a',b'browser resource',tarfile.REGTYPE)])
        resources=volume.create(self.bundle,digest,self.image)
        # Real writable profile/save sentinels, not mocked filesystem calls.
        marker=self.root/'marker';marker.write_bytes(b'private state')
        for name in ('/home/browser/keep','/native/quake-user/keep'):
            volume.run(['debugfs','-w','-R','write '+str(marker)+' '+name,str(self.image)])
        deployment=self.root/'deployment';deployment.mkdir()
        owner=store.SystemRootStore(deployment)
        owner.publish(self.image,resources,digest,'a'*32)
        before,receipt=owner.active(digest)
        payloads={'native/quake/id1/pak0.pak':b'PACKzero',
                  'native/quake/id1/pak1.pak':b'PACKone'}
        first=self.root/'install.raw';evidence=self.root/'install';evidence.mkdir()
        files=store.install_paks(before,first,payloads,resources,evidence)
        for name in ('/home/browser/keep','/native/quake-user/keep'):
            self.assertEqual(volume.debug(first,'cat '+name),b'private state')
        owner.publish(first,files,digest,'b'*32)
        active,receipt=owner.active(digest)
        initial_receipt=owner.receipt.read_bytes()
        initial_digest=hashlib.sha256(active.read_bytes()).hexdigest()
        alias=self.root/'active-alias.raw';alias.hardlink_to(active)
        for candidate in (active,alias):
            with patch.object(store,'retire_command') as retire:
                with self.assertRaisesRegex(ValueError,'aliases active'):
                    owner.publish(candidate,files,digest,'e'*32)
                retire.assert_not_called()
        self.assertEqual(hashlib.sha256(active.read_bytes()).hexdigest(),initial_digest)
        staged=self.root/'runtime.raw';runtime=self.root/'runtime';runtime.mkdir()
        store.stage_command(active,staged,['vkquake','+vid_vsync','0'],runtime)
        self.assertEqual(volume.debug(staged,'cat /native/quake-command'),b'\0'.join([b'vkquake',b'+vid_vsync',b'0',b'']))
        self.assertEqual(owner.receipt.read_bytes(),initial_receipt)
        with patch.object(store,'verify',side_effect=ValueError('host validator rejected')):
            with self.assertRaisesRegex(ValueError,'validator rejected'):
                owner.publish(staged,files,digest,'c'*32)
        self.assertEqual(owner.receipt.read_bytes(),initial_receipt)
        self.assertEqual(hashlib.sha256(active.read_bytes()).hexdigest(),initial_digest)
        updated=dict(payloads);updated['native/quake/id1/pak1.pak']=b'PACKupdated'
        update=self.root/'update.raw';up=self.root/'update';up.mkdir()
        files=store.install_paks(active,update,updated,resources,up)
        owner.publish(update,files,digest,'d'*32)
        active,receipt=owner.active(digest)
        for name in ('/home/browser/keep','/native/quake-user/keep'):
            self.assertEqual(volume.debug(active,'cat '+name),b'private state')
        self.assertEqual(volume.debug(active,'cat /native/quake/id1/pak1.pak'),b'PACKupdated')
        self.assertNotIn('Type: regular',volume.debug(active,'stat /native/quake-command').decode())
        self.assertTrue(before.exists())  # Prior generation remains evidence.

if __name__ == '__main__': unittest.main()

"""Behavioral coverage for reusable build stages; run on the build runner."""
import tempfile
import unittest
import os
import json
from pathlib import Path
from unittest.mock import patch
from types import SimpleNamespace
from build_stage import content_digest, outputs, stage


class BuildStage(unittest.TestCase):
    def test_remount_keeps_identity_but_another_filesystem_does_not(self):
        from build_stage import file_identity, _filesystem_ids
        class File:
            device=100
            def stat(self):
                return SimpleNamespace(st_dev=self.device,st_ino=7,st_size=12,
                    st_mtime_ns=30,st_ctime_ns=40,st_mode=0o100644)
        file=File()
        with patch.dict(_filesystem_ids,{},clear=True):
            with patch('build_stage.os.statvfs',return_value=SimpleNamespace(f_fsid=123)):
                before=file_identity(file)
                file.device=101
                self.assertEqual(file_identity(file),before)
            file.device=102
            with patch('build_stage.os.statvfs',return_value=SimpleNamespace(f_fsid=456)):
                self.assertNotEqual(file_identity(file),before)

    def test_digest_reuses_renamed_files_and_detects_restored_mtime_edits(self):
        with tempfile.TemporaryDirectory() as temporary:
            root=Path(temporary);tree=root/'tree';tree.mkdir();source=tree/'source';source.write_bytes(b'one')
            cache={};first=content_digest(source,cache);stat=source.stat()
            moved=root/'moved';tree.rename(moved);renamed=moved/'source'
            with patch('build_stage.hashlib.file_digest',side_effect=AssertionError('rehash')):
                self.assertEqual(content_digest(renamed,cache),first)
            renamed.write_bytes(b'two')
            os.utime(renamed,ns=(stat.st_atime_ns,stat.st_mtime_ns))
            self.assertNotEqual(content_digest(renamed,cache),first)

    def test_stage_source_cache_reuse_migration_and_restored_mtime_edit(self):
        with tempfile.TemporaryDirectory() as temporary:
            root=Path(temporary);source=root/'source';output=root/'output';receipt=root/'receipt.json'
            source.write_text('one');calls=[]
            def produce():
                calls.append(1);output.write_text(source.read_text());return str(output)
            def build():return stage(receipt,[source],produce,lambda value:[Path(value)])
            build()
            with patch('build_stage.hashlib.file_digest',side_effect=AssertionError('rehash')):
                build()
            old=json.loads(receipt.read_text());old.pop('source_cache');receipt.write_text(json.dumps(old))
            build();self.assertEqual(len(calls),1)
            self.assertTrue(json.loads(receipt.read_text())['source_cache'])
            stat=source.stat();source.write_text('two');os.utime(source,ns=(stat.st_atime_ns,stat.st_mtime_ns))
            build();self.assertEqual(len(calls),2);self.assertEqual(output.read_text(),'two')

    def test_output_snapshot_detects_symlink_retargeting(self):
        with tempfile.TemporaryDirectory() as temporary:
            root=Path(temporary);one=root/'one';two=root/'two';link=root/'link'
            one.write_bytes(b'one');two.write_bytes(b'two');link.symlink_to(one)
            before=outputs([link]);link.unlink();link.symlink_to(two)
            self.assertNotEqual(outputs([link]),before)

    def test_reuse_changes_deletion_and_failure(self):
        with tempfile.TemporaryDirectory() as temporary:
            root=Path(temporary); source=root/'source'; output=root/'output'; receipt=root/'receipt.json'
            source.write_text('one'); calls=[]
            def produce():
                calls.append(1); output.write_text(source.read_text()); return str(output)
            def build(dependency=None):
                return stage(receipt,[source],produce,lambda value:[Path(value)],dependency)
            build();build();self.assertEqual(len(calls),1)
            source.write_text('two');build();self.assertEqual(output.read_text(),'two')
            output.unlink();build();self.assertEqual(len(calls),3)
            output.write_text('changed');build();self.assertEqual(output.read_text(),'two')
            build('new-toolchain');self.assertEqual(len(calls),5)
            source.write_text('three')
            def fail():raise RuntimeError('compiler failed')
            with self.assertRaises(RuntimeError):stage(receipt,[source],fail,lambda value:[Path(value)])
            self.assertFalse(receipt.exists())

    def test_source_change_during_build_does_not_publish(self):
        with tempfile.TemporaryDirectory() as temporary:
            root=Path(temporary);source=root/'source';output=root/'output';receipt=root/'receipt.json'
            source.write_text('one')
            def produce():
                output.write_text('one');source.write_text('two');return str(output)
            with self.assertRaises(RuntimeError):stage(receipt,[source],produce,lambda value:[Path(value)])
            self.assertFalse(receipt.exists())

    def test_consumer_only_recipe_is_ignored_but_new_producer_is_tracked(self):
        with tempfile.TemporaryDirectory() as temporary:
            root=Path(temporary);sources=root/'sources';sources.mkdir()
            source=sources/'build.py';source.write_text('producer')
            consumer=sources/'admit.py';consumer.write_text('consumer')
            output=root/'archive';receipt=root/'receipt.json';calls=[]
            def produce():
                calls.append(1);consumer.write_text('consumer changed during build')
                output.write_text(source.read_text());return str(output)
            def build():
                return stage(receipt,[sources],produce,lambda value:[Path(value)],ignored_sources=[consumer])
            build();consumer.unlink();build();self.assertEqual(len(calls),1)
            consumer.write_text('new consumer');build();self.assertEqual(len(calls),1)
            (sources/'dependency.py').write_text('new producer dependency')
            build();self.assertEqual(len(calls),2)
            source.write_text('changed producer');build();self.assertEqual(len(calls),3)


if __name__=='__main__':unittest.main()

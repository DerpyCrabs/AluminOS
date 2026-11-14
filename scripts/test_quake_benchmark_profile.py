"""Ext4 transaction fixtures; run on the build runner only."""
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
import quake_benchmark_profile as profile
sys.path.insert(0,str(Path(__file__).resolve().parents[1]/'toolchains/vkquake'))
from linux_vm import install_benchmark_arguments
from timing import benchmark_arguments

class ProfileTests(unittest.TestCase):
    def run_command(self,*args,**kwargs):
        return subprocess.run(args,check=True,**kwargs)
    def debug(self,image,command):
        return subprocess.run(['debugfs','-R',command,str(image)],check=True,capture_output=True).stdout
    def mutate(self,command):
        self.run_command('debugfs','-w','-R',command,str(self.image),capture_output=True)
    def setUp(self):
        self.temp=tempfile.TemporaryDirectory();self.addCleanup(self.temp.cleanup)
        self.directory=Path(self.temp.name);self.image=self.directory/'root.ext4'
        with self.image.open('wb') as output:output.truncate(32*1024*1024)
        self.run_command('mkfs.ext4','-q','-F',str(self.image),capture_output=True)
        self.payload=self.directory/'payload';self.payload.write_bytes(b'ordinary config and save\n')
        for path in ('/native','/native/quake-user') :self.mutate('mkdir '+path)
        self.mutate(f'write {self.payload} /native/quake-user/config.cfg')
    def install(self):profile.install(self.image,self.debug,self.run_command)
    def retire(self):profile.retire(self.image,self.debug,self.run_command)
    def assert_ordinary(self):
        self.assertEqual(self.debug(self.image,'cat /native/quake-user/config.cfg'),self.payload.read_bytes())
    def test_linux_runtime_arguments_reach_guest_shell(self):
        self.mutate('mkdir /etc')
        arguments=install_benchmark_arguments(self.image,self.directory,0,True,self.run_command)
        contents=self.debug(self.image,'cat /etc/quake-benchmark.args')
        guest_input=self.directory/'guest-args';guest_input.write_bytes(contents)
        result=self.run_command('bash','-c','mapfile -t args < "$1"; printf "%s\\0" "${args[@]}"','bash',str(guest_input),capture_output=True)
        self.assertEqual(result.stdout.decode().split('\0')[:-1],benchmark_arguments(0,True))
        self.assertEqual(arguments,benchmark_arguments(0,True))
        self.assert_ordinary()
        self.run_command('e2fsck','-fn',str(self.image),capture_output=True)
    def test_clean_install_and_nested_cleanup_preserve_ordinary_profile(self):
        self.install()
        self.assertNotIn(b'config.cfg',self.debug(self.image,'ls -p '+profile.PATH))
        self.mutate('mkdir '+profile.PATH+'/id1')
        self.mutate(f'write {self.payload} {profile.PATH}/id1/config.cfg')
        self.retire();self.assert_ordinary()
        self.assertNotIn(b'Inode:',self.debug(self.image,'stat '+profile.PATH))
        self.run_command('e2fsck','-fn',str(self.image),capture_output=True)
    def test_conflict_preserves_existing_data(self):
        self.mutate('mkdir '+profile.PATH)
        self.mutate(f'write {self.payload} {profile.PATH}/save.sav')
        with self.assertRaises(ValueError):self.install()
        self.assertEqual(self.debug(self.image,'cat '+profile.PATH+'/save.sav'),self.payload.read_bytes())
        self.assert_ordinary()
    def test_symlink_rejected_before_any_removal(self):
        self.install()
        self.mutate(f'write {self.payload} {profile.PATH}/config.cfg')
        self.mutate('symlink '+profile.PATH+'/escape /native/quake-user')
        with self.assertRaises(ValueError):self.retire()
        self.assertEqual(self.debug(self.image,'cat '+profile.PATH+'/config.cfg'),self.payload.read_bytes())
        self.assert_ordinary()
    def test_abnormal_name_rejected(self):
        self.install()
        self.mutate(f'write {self.payload} {profile.PATH}/.hidden')
        with self.assertRaises(ValueError):self.retire()
        self.assert_ordinary()

if __name__=='__main__':unittest.main()
